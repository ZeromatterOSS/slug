//! Complete borrowed owner input frontier and phase-local quota accounting.

#[cfg(test)]
use slug_build_api_v2::RunfilesRepositoryMapping;
use slug_configuration_v2::SlugConfiguration;
use starlark_map::Hashed;
use starlark_map::small_map::BoundedMapError;

use super::*;

#[cfg(test)]
mod tests;

/// A phase-local borrowed audit. No semantic identity uses its accounting or
/// pointer memo; they only prevent retaining inputs beyond publication limits.
#[derive(Default)]
pub(super) struct Audit {
    pub(super) native: PublishedValueArenaBuilder,
    actions: ContextBodies<ConfiguredActionOwnerContext>,
    toolchains: ContextBodies<crate::result::ConfiguredActionToolchainContext>,
}

struct ContextBodies<T> {
    seen: SmallMap<usize, Arc<T>>,
    scratch: usize,
}

impl<T> Default for ContextBodies<T> {
    fn default() -> Self {
        Self {
            seen: SmallMap::new(),
            scratch: 0,
        }
    }
}

impl<T> ContextBodies<T> {
    /// Pay every reference and audit a body on its first encounter. The
    /// temporary guards keep addresses live until the configured audit ends.
    fn first(
        &mut self,
        audit: &mut PublishedValueArenaBuilder,
        value: &Arc<T>,
    ) -> Result<bool, String> {
        audit
            .charge_owner_edge()
            .map_err(|error| error.to_string())?;
        audit.charge_visit().map_err(|error| error.to_string())?;
        let key = Hashed::new(Arc::as_ptr(value) as usize);
        let mut charge = |work, bytes| -> Result<(), String> {
            let mut scratch = audit.producer_scratch();
            for _ in 0..work {
                scratch.charge_visit().map_err(|error| error.to_string())?;
            }
            if bytes != 0 {
                scratch
                    .charge_bytes(bytes)
                    .map_err(|error| error.to_string())?;
            }
            self.scratch += bytes;
            Ok(())
        };
        let map_error = |error| match error {
            BoundedMapError::Operation(error) => error,
            error => format!("configured context memo: {error:?}"),
        };
        let seen = self
            .seen
            .get_hashed_bounded(key.hash(), |prior| Ok(prior == key.key()), &mut charge)
            .map_err(map_error)?;
        if let Some(seen) = seen {
            debug_assert!(Arc::ptr_eq(seen, value));
            return Ok(false);
        }
        self.seen
            .try_insert_unique_hashed_bounded(key, value.clone(), charge)
            .map_err(map_error)?;
        Ok(true)
    }
}

impl Audit {
    pub(super) fn intrinsic_shape(&self) -> PublicationShape {
        let mut shape = self.native.owner_draft_shape();
        shape.bytes -= self.actions.scratch + self.toolchains.scratch;
        shape
    }

    pub(super) fn bytes(&mut self, bytes: usize) -> Result<(), String> {
        self.native.charge_visit().map_err(|e| e.to_string())?;
        self.native.charge_bytes(bytes).map_err(|e| e.to_string())
    }
    pub(super) fn row<T>(&mut self) -> Result<(), String> {
        self.bytes(size_of::<T>())
    }
    pub(super) fn text(&mut self, value: &str) -> Result<(), String> {
        self.bytes(value.len().saturating_add(size_of::<CompactString>()))
    }
    pub(super) fn depth(&mut self, depth: usize) -> Result<(), String> {
        self.native.observe_depth(depth).map_err(|e| e.to_string())
    }
    pub(super) fn edge(&mut self) -> Result<(), String> {
        self.native.charge_owner_edge().map_err(|e| e.to_string())?;
        self.row::<usize>()
    }
    pub(super) fn label(&mut self, label: &slug_identity_v2::CanonicalLabel) -> Result<(), String> {
        self.row::<slug_identity_v2::CanonicalLabel>()?;
        self.text(label.package().repo().as_str())?;
        self.text(label.package().package().as_str())?;
        self.text(label.target().as_str())?;
        if let Some(mapping) = label.mapping_id() {
            self.text(mapping.as_str())?;
        }
        Ok(())
    }
    pub(super) fn key(&mut self, key: &ConfiguredTargetKey) -> Result<(), String> {
        self.configured_key(key, false)
    }
    pub(super) fn input_key(&mut self, key: &ConfiguredTargetKey) -> Result<(), String> {
        self.configured_key(key, true)
    }
    fn configured_key(
        &mut self,
        key: &ConfiguredTargetKey,
        share_label: bool,
    ) -> Result<(), String> {
        self.row::<ConfiguredTargetKey>()?;
        self.key_label(key.label_owner(), share_label)?;
        if let Some(config) = key.configuration().slug_configuration() {
            self.configuration(config)?;
        } else {
            // The legacy key remains structural too: budget its complete typed
            // option data without constructing its serialization during audit.
            self.text(
                key.configuration()
                    .checksum()
                    .expect("legacy checksum")
                    .as_str(),
            )?;
            for option in key.configuration().starlark_options().iter() {
                use slug_configuration_v2::StarlarkOptionValue as V;
                self.row::<slug_configuration_v2::StarlarkOption>()?;
                self.label(option.label())?;
                match option.value() {
                    V::Label(value) => self.label(value)?,
                    V::Integer(value) => {
                        self.bytes((value.bits() as usize).saturating_add(7) / 8 + 1)?
                    }
                    V::Boolean(_) => {}
                    V::String(value) => self.text(value)?,
                    V::StringList(values) | V::StringSet(values) => {
                        for value in &**values {
                            self.text(value)?;
                        }
                    }
                }
            }
        }
        if let Some(platform) = key.toolchain_execution_platform() {
            self.key_label(platform, share_label)?;
        }
        Ok(())
    }
    fn key_label(
        &mut self,
        label: &Arc<slug_identity_v2::CanonicalLabel>,
        share_label: bool,
    ) -> Result<(), String> {
        if share_label {
            self.native
                .audit_owner_shared_label(label)
                .map_err(|e| e.to_string())
        } else {
            self.native
                .charge_bytes(2 * size_of::<usize>())
                .map_err(|e| e.to_string())?;
            self.label(label)
        }
    }
    pub(super) fn configuration(&mut self, config: &SlugConfiguration) -> Result<(), String> {
        self.native
            .audit_owner_configuration_bytes(config)
            .map_err(|e| e.to_string())
    }
    pub(super) fn node_key(&mut self, key: &ConfiguredNodeKey) -> Result<(), String> {
        match key {
            ConfiguredNodeKey::Configured(key) => self.input_key(key),
            ConfiguredNodeKey::Null(label) => {
                self.row::<Arc<slug_identity_v2::CanonicalLabel>>()?;
                self.key_label(label, true)
            }
        }
    }
    pub(super) fn callable(&mut self, value: FrozenValue) -> Result<(), String> {
        self.row::<CallableWitness>()?;
        let inspection = inspect_function_symbol(value.to_value()).ok_or_else(|| {
            "configured implementation requires an actual Starlark Def".to_owned()
        })?;
        if let FunctionSymbolStateRef::Global { name } = inspection.state() {
            self.text(name)?;
        }
        let owner = slug_loading_v2::function_owner::function_symbol_owner_ref(value.to_value())
            .map_err(|e| e.to_string())?
            .ok_or_else(|| {
                "configured implementation requires a structural function owner".to_owned()
            })?;
        self.native
            .audit_owner_shape_at_depth(owner, 1)
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    pub(super) fn coerced(
        &mut self,
        value: &CoercedAttributeValue,
        depth: usize,
    ) -> Result<(), String> {
        use CoercedAttributeValue as V;
        self.depth(depth)?;
        self.row::<CoercedAttributeValue>()?;
        match value {
            V::None | V::Boolean(_) | V::Integer(_) => {}
            V::Label(value) => self.key_label(value, true)?,
            V::Output(value) => self.label(value)?,
            V::LabelList(values) => {
                self.bytes(2 * size_of::<usize>())?;
                for value in &**values {
                    self.edge()?;
                    self.row::<Arc<slug_identity_v2::CanonicalLabel>>()?;
                    self.key_label(value, true)?;
                }
            }
            V::OutputList(values) => {
                for value in &**values {
                    self.edge()?;
                    self.label(value)?;
                }
            }
            V::String(value) => self.text(value)?,
            V::StringList(values) => {
                for value in &**values {
                    self.edge()?;
                    self.text(value)?;
                }
            }
            V::IntegerList(values) => {
                for _ in &**values {
                    self.edge()?;
                    self.row::<i32>()?;
                }
            }
            V::StringDict(values) => {
                for (key, value) in &**values {
                    self.edge()?;
                    self.text(key)?;
                    self.text(value)?;
                }
            }
            V::StringListDict(values) => {
                for (key, values) in &**values {
                    self.edge()?;
                    self.text(key)?;
                    for value in &**values {
                        self.edge()?;
                        self.text(value)?;
                    }
                }
            }
            V::StringKeyedLabelDict(values) => {
                for (key, value) in &**values {
                    self.edge()?;
                    self.text(key)?;
                    self.label(value)?;
                }
            }
            V::LabelKeyedStringDict(values) => {
                for (key, value) in &**values {
                    self.edge()?;
                    self.label(key)?;
                    self.text(value)?;
                }
            }
            V::LabelListDict(values) => {
                for (key, values) in &**values {
                    self.edge()?;
                    self.text(key)?;
                    for value in &**values {
                        self.edge()?;
                        self.label(value)?;
                    }
                }
            }
            V::Selector {
                branches,
                default,
                no_match_error,
            } => {
                for (key, value) in &**branches {
                    self.edge()?;
                    self.label(key)?;
                    self.coerced(value, depth + 1)?;
                }
                if let Some(value) = default {
                    self.edge()?;
                    self.coerced(value, depth + 1)?;
                }
                if let Some(message) = no_match_error {
                    self.edge()?;
                    self.row::<[usize; 2]>()?;
                    self.bytes(message.len())?;
                }
            }
            V::Concatenation(left, right) => {
                self.edge()?;
                self.coerced(left, depth + 1)?;
                self.edge()?;
                self.coerced(right, depth + 1)?;
            }
        }
        Ok(())
    }
    pub(super) fn group(&mut self, group: &ConfiguredExecGroup) -> Result<(), String> {
        self.row::<ConfiguredExecGroup>()?;
        match group {
            ConfiguredExecGroup::Default => Ok(()),
            ConfiguredExecGroup::Named(name) => self.text(name),
            ConfiguredExecGroup::Automatic(label) => self.label(label),
        }
    }
    pub(super) fn toolchain(
        &mut self,
        context: &Arc<crate::result::ConfiguredActionToolchainContext>,
    ) -> Result<(), String> {
        if !self.toolchains.first(&mut self.native, context)? {
            return Ok(());
        }
        self.row::<crate::result::ConfiguredActionToolchainContext>()?;
        self.input_key(context.execution_platform())?;
        for row in context.rows() {
            self.edge()?;
            self.row::<crate::result::ConfiguredToolchainContextRow>()?;
            self.input_key(row.requested())?;
            self.input_key(row.actual())?;
            if let Some(selected) = row.selected() {
                self.row::<crate::result::ConfiguredToolchainSelection>()?;
                self.label(selected.declaration())?;
                self.input_key(selected.implementation())?;
                self.input_key(selected.actual_implementation())?;
                self.row::<AnalysisValue>()?;
                self.native
                    .audit_owner_provider_occurrence(selected.info())
                    .map_err(|e| e.to_string())?;
                if let Some(info) = selected.template_variable_info() {
                    self.row::<AnalysisValue>()?;
                    self.row::<slug_build_api_v2::TemplateVariableInfo>()?;
                    for (key, value) in info.variables().iter() {
                        self.edge()?;
                        self.text(key)?;
                        self.text(value)?;
                    }
                }
            }
        }
        Ok(())
    }
    pub(super) fn action_context(
        &mut self,
        context: &Arc<ConfiguredActionOwnerContext>,
    ) -> Result<(), String> {
        if !self.actions.first(&mut self.native, context)? {
            return Ok(());
        }
        self.row::<ConfiguredActionOwnerContext>()?;
        self.input_key(context.owner())?;
        self.group(context.exec_group())?;
        if let Some(platform) = context.execution_platform() {
            self.input_key(platform)?;
        }
        for fact in [context.platform_fact(), context.raw_platform_fact()]
            .into_iter()
            .flatten()
        {
            self.row::<crate::result::PlatformSemanticFact>()?;
            for (key, value) in &*fact.exec_properties {
                self.edge()?;
                self.text(key)?;
                self.text(value)?;
            }
            if let Some(error) = &fact.missing_toolchain_error {
                self.text(error)?;
            }
        }
        for constraint in context.platform_constraints() {
            self.edge()?;
            self.row::<crate::result::ConfiguredActionPlatformConstraint>()?;
            self.input_key(constraint.constraint_value())?;
            self.input_key(constraint.constraint_setting())?;
            if let Some(label) = constraint.default_constraint_value() {
                self.label(label)?;
            }
        }
        if let Some(toolchain) = context.toolchain() {
            self.toolchain(toolchain)?;
        }
        Ok(())
    }
    pub(super) fn runfiles(
        &mut self,
        packages: &RunfilesPackageDepset,
        depth: usize,
    ) -> Result<(), String> {
        self.depth(depth)?;
        self.edge()?;
        let entry_visits = self.native.charged_visits();
        self.native
            .audit_owner_runfiles_packages(packages, depth)
            .map_err(|error| {
                let visits = self.native.charged_visits() - entry_visits;
                let progress = self.native.owner_runfiles_audit_progress();
                format!(
                    "runfiles package audit after {visits} visits (draft has {progress}): {error}"
                )
            })
    }

    #[cfg(test)]
    fn runfiles_mapping(&mut self, mapping: &RunfilesRepositoryMapping) -> Result<(), String> {
        self.native
            .audit_owner_runfiles_mapping_view(mapping)
            .map_err(|e| e.to_string())
    }
}
