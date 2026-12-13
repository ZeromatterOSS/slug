//! Borrowed configured-input families, before any snapshot is retained.
use super::*;

impl Audit {
    pub(super) fn dependency_inputs(
        &mut self,
        dependencies: &[PreparedDependency],
        configured_attributes: &[PreparedConfiguredAttribute],
        resolved_attributes: &[ResolvedRuleAttribute],
    ) -> Result<Vec<DependencyValidity>, String> {
        let rows = dependencies.len();
        self.bytes(rows.saturating_mul(size_of::<DependencyValidity>()))?;
        let mut validity = Vec::new();
        validity
            .try_reserve_exact(rows)
            .map_err(|_| "configured dependency validity allocation failed".to_owned())?;
        if validity.capacity() > rows {
            return Err("configured dependency validity allocation exceeds its forecast".into());
        }
        for dependency in dependencies {
            self.edge()?;
            self.native.charge_visit().map_err(|e| e.to_string())?;
            self.node_key(&dependency.key)?;
            self.text(&dependency.attribute)?;
            let alias = if dependency.repr_kind == slug_build_api_v2::AnalysisTargetReprKind::Alias
            {
                self.label(&dependency.requested)?;
                self.bytes(2 * size_of::<usize>())?;
                Some(Arc::new(dependency.requested.clone()))
            } else {
                None
            };
            let providers = self
                .native
                .snapshot_owner_dependency_providers(&dependency.providers)
                .map_err(|e| e.to_string())?;
            if let Some(executable) = &dependency.executable {
                self.native
                    .audit_owner_files_to_run(executable)
                    .map_err(|e| e.to_string())?;
            }
            validity.push(DependencyValidity {
                key: dependency.key.clone(),
                repr_kind: dependency.repr_kind,
                alias,
                providers,
                attribute: dependency.attribute.clone(),
                filtered: dependency.filtered,
                executable: dependency.executable.clone(),
            });
        }
        for attribute in configured_attributes {
            self.edge()?;
            self.row::<ConfiguredAttributeMetadata>()?;
            if let Some(owner) = &attribute.owner {
                self.row::<SubruleIdentity>()?;
                self.label(owner.defining_label())?;
                self.text(owner.exported_name())?;
            }
            if let Some(name) = &attribute.user_name {
                self.text(name)?;
            }
            self.native
                .audit_owner_native(&attribute.value)
                .map_err(|e| e.to_string())?;
        }
        for attribute in resolved_attributes {
            self.edge()?;
            self.row::<ResolvedAttributeMetadata>()?;
            self.text(&attribute.declaration_name)?;
            self.bytes(2 * size_of::<usize>())?;
            self.coerced(&attribute.value, 0)?;
        }
        Ok(validity)
    }
    pub(super) fn execution_inputs(
        &mut self,
        exec_groups: &ConfiguredExecGroupCollection,
    ) -> Result<(), String> {
        self.row::<ConfiguredExecGroupCollection>()?;
        for row in exec_groups.rows() {
            self.edge()?;
            self.row::<crate::execution_groups::ConfiguredExecGroupRow>()?;
            self.group(row.identity())?;
            for requirement in row.requirements() {
                self.edge()?;
                self.label(requirement.label())?;
            }
            for label in row.constraints() {
                self.edge()?;
                self.label(label)?;
            }
            self.action_context(row.action_context())?;
            for closure in row.owner_runfiles_packages() {
                self.edge()?;
                self.row::<crate::result::RunfilesPackageClosureRow>()?;
                self.node_key(closure.owner_key())?;
                self.runfiles(closure.owner_packages(), 0)?;
            }
        }
        for requirement in exec_groups.default_declared_requirements() {
            self.edge()?;
            self.label(requirement.label())?;
        }
        let topology = exec_groups.toolchain_topology();
        self.row::<crate::result::ToolchainTopology>()?;
        for platform in topology.candidate_execution_platforms() {
            self.edge()?;
            self.input_key(platform)?;
        }
        if let Some(platform) = topology.known_preferred_execution_platform() {
            self.input_key(platform)?;
        }
        if let Some(toolchain) = topology.toolchain() {
            self.toolchain(toolchain)?;
        }
        Ok(())
    }
    pub(super) fn configuration_inputs(
        &mut self,
        platform_cpu: &str,
        workspace_status: &WorkspaceStatusArtifacts,
        runfiles_packages: &RunfilesPackageDepset,
        cc_context: &CcContextProjection,
    ) -> Result<(), String> {
        self.text(platform_cpu)?;
        self.row::<WorkspaceStatusArtifacts>()?;
        for artifact in [workspace_status.stable(), workspace_status.volatile()] {
            self.bytes(
                artifact
                    .root()
                    .workspace()
                    .as_path()
                    .as_os_str()
                    .as_encoded_bytes()
                    .len(),
            )?;
        }
        self.runfiles(runfiles_packages, 0)?;
        self.row::<CcContextProjection>()?;
        if let Some(config) = cc_context.owner_configuration() {
            self.configuration(config)?;
        }
        if let Some(features) = cc_context.owner_features() {
            for value in features.enabled().iter().chain(features.disabled()) {
                self.edge()?;
                self.text(value)?;
            }
        }
        self.action_context(cc_context.owner_default_execution())?;
        Ok(())
    }
}
