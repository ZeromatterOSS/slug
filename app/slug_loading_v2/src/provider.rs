/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file in the root directory
 * of this source tree. You may select, at your option, one of the
 * above-listed licenses.
 */

use std::alloc::Layout;
use std::cell::OnceCell;
use std::cell::RefCell;
use std::fmt;
use std::hash::Hash;
use std::mem::size_of;
use std::num::NonZeroU64;
#[cfg(test)]
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use crate::bzl_module::semantic_evaluation::budget::Budget;
use crate::source_table::CertifiedSourceTable;
use crate::source_table::SourceTableCapture;
#[path = "provider/source_table_context.rs"]
mod source_table_context;

use allocative::Allocative;
use compact_str::CompactString;
use dupe::Dupe;
use slug_build_api_v2::AnalysisDepset;
use slug_build_api_v2::AnalysisDepsetOccurrence;
use slug_build_api_v2::AnalysisValue;
use slug_build_api_v2::AnalysisValueType;
use slug_build_api_v2::DepsetBuild;
use slug_build_api_v2::DepsetBuildError;
use slug_build_api_v2::DepsetOrder;
use slug_build_api_v2::DepsetSuccessor;
use slug_build_api_v2::DepsetView;
use slug_build_api_v2::ProviderId;
use slug_build_api_v2::ProviderIdentity;
use slug_build_api_v2::ProviderOccurrence;
use slug_build_api_v2::build_depset;
use slug_build_api_v2::published_value::PublishedBuiltinProviderId;
use slug_build_api_v2::published_value::PublishedProvider;
use slug_build_api_v2::traverse_depset;
use slug_identity_v2::CanonicalLabel;
use starlark::__macro_refs::Either;
use starlark::any::ProvidesStaticType;
use starlark::environment::Methods;
use starlark::environment::MethodsBuilder;
use starlark::environment::MethodsStatic;
use starlark::eval::Arguments;
use starlark::eval::Evaluator;
use starlark::eval::ExecutionBudget;
use starlark::eval::ExecutionLimit;
use starlark::starlark_module;
use starlark::values::AllocValue;
use starlark::values::Demand;
use starlark::values::Freeze;
use starlark::values::FreezeError;
use starlark::values::FreezeResult;
use starlark::values::Freezer;
use starlark::values::FrozenHeap;
use starlark::values::FrozenValue;
use starlark::values::Heap;
use starlark::values::NoSerialize;
use starlark::values::StarlarkValue;
use starlark::values::Trace;
use starlark::values::UnpackValue;
use starlark::values::Value;
use starlark::values::ValueIdentity;
use starlark::values::ValueLike;
use starlark::values::dict::DictRef;
use starlark::values::list::ListRef;
use starlark::values::starlark_value;
use starlark::values::structs::StarlarkStructuralValue;
use starlark::values::structs::starlark_structural_is_immutable;
use starlark::values::structs::write_starlark_structural_hash;
use starlark::values::tuple::AllocTuple;
use starlark::values::tuple::TupleRef;
use starlark::values::typing::StarlarkCallable;
use starlark_map::StarlarkHasher;
use starlark_map::small_map::SmallMap;

use crate::bzl_module::BzlLoadManifest;
use crate::bzl_module::BzlModuleIdentity;
use crate::bzl_module::BzlModuleSourceProvenance;
use crate::bzl_module::manifest_starlark_sources;
use crate::bzl_visibility::BzlLoadVisibility;
use crate::starlark_label::StarlarkLabel;
pub use crate::starlark_label::alloc_budgeted_frozen_starlark_label;

mod depset_budget;
pub use depset_budget::alloc_budgeted_analysis_dict;
mod depset_freeze;
mod feature_flag_info;
mod output_group;
mod run_environment_info;
mod template_variable_info;
pub(crate) use feature_flag_info::FeatureFlagInfoConstructor;
pub use feature_flag_info::alloc_budgeted_frozen_feature_flag_info;
pub use feature_flag_info::alloc_frozen_feature_flag_info;
pub use feature_flag_info::feature_flag_info;
pub use output_group::StarlarkOutputGroupInfo;
pub(crate) use run_environment_info::RunEnvironmentInfo;
pub use run_environment_info::alloc_budgeted_frozen_run_environment_info;
pub use run_environment_info::alloc_frozen_run_environment_info;
pub use run_environment_info::run_environment_info;
pub use run_environment_info::run_environment_info_ref;
pub(crate) use template_variable_info::TemplateVariableInfoConstructor;
pub use template_variable_info::alloc_budgeted_frozen_template_variable_info;
pub use template_variable_info::alloc_frozen_template_variable_info;
pub use template_variable_info::template_variable_info;
pub use template_variable_info::template_variable_info_ref;

/// Borrow the actual Label owner before projecting an owned canonical label.
pub fn starlark_label_ref(value: Value<'_>) -> Option<&CanonicalLabel> {
    StarlarkLabel::from_value(value).map(StarlarkLabel::canonical)
}

pub fn starlark_label(value: Value<'_>) -> Option<CanonicalLabel> {
    StarlarkLabel::from_value(value).map(|value| value.canonical().clone())
}

pub fn alloc_starlark_label<'v>(heap: Heap<'v>, label: CanonicalLabel) -> Value<'v> {
    heap.alloc_simple(StarlarkLabel::new(label))
}

pub fn alloc_frozen_starlark_label(
    heap: &starlark::values::FrozenHeap,
    label: CanonicalLabel,
) -> FrozenValue {
    heap.alloc(StarlarkLabel::new(label))
}

/// A built-in provider identity that is usable as a key but has no Starlark
/// constructor. Bazel prints all built-in provider keys with function syntax,
/// including providers whose Java implementation has no self-call method.
#[derive(Debug, ProvidesStaticType, NoSerialize, Allocative)]
pub(crate) struct BuiltinProviderKey {
    name: &'static str,
}

impl BuiltinProviderKey {
    pub(crate) const fn new(name: &'static str) -> Self {
        Self { name }
    }
}

impl fmt::Display for BuiltinProviderKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<function {}>", self.name)
    }
}

starlark::starlark_simple_value!(BuiltinProviderKey);

#[starlark_value(type = "Provider")]
impl<'v> StarlarkValue<'v> for BuiltinProviderKey {
    fn write_hash(&self, hasher: &mut StarlarkHasher) -> starlark::Result<()> {
        self.name.hash(hasher);
        Ok(())
    }

    fn equals(&self, other: Value<'v>) -> starlark::Result<bool> {
        Ok(Self::from_value(other).is_some_and(|other| self.name == other.name))
    }
}

/// Builtin callable and configured-target provider key.
#[derive(Debug, ProvidesStaticType, NoSerialize, Allocative)]
pub(crate) struct OutputGroupInfo;

impl fmt::Display for OutputGroupInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<function OutputGroupInfo>")
    }
}

starlark::starlark_simple_value!(OutputGroupInfo);

#[starlark_value(type = "OutputGroupInfo")]
impl<'v> StarlarkValue<'v> for OutputGroupInfo {
    fn invoke(
        &self,
        _me: Value<'v>,
        args: &Arguments<'v, '_>,
        eval: &mut Evaluator<'v, '_, '_>,
    ) -> starlark::Result<Value<'v>> {
        output_group::construct(args, eval)
    }

    fn equals(&self, other: Value<'v>) -> starlark::Result<bool> {
        Ok(Self::from_value(other).is_some())
    }

    fn write_hash(&self, hasher: &mut StarlarkHasher) -> starlark::Result<()> {
        "OutputGroupInfo provider".hash(hasher);
        Ok(())
    }
}

#[derive(Debug, ProvidesStaticType)]
pub(crate) struct BzlEvaluationContext {
    source_label: CompactString,
    source_identity: BzlModuleIdentity,
    source_table: SourceTableCapture,
    publication_work: RefCell<Budget>,
    bzl_load_visibility: RefCell<Option<BzlLoadVisibility>>,
}

/// Runtime-only source context for invoking a retained transition callable.
/// It lets loading-owned `Label()` resolve against the defining Bzl manifest
/// without exposing loading's broader mutable evaluation state.
#[derive(Debug, ProvidesStaticType)]
pub struct TransitionEvaluationContext(BzlEvaluationContext);

impl TransitionEvaluationContext {
    pub(crate) fn with_table(
        identity: BzlModuleIdentity,
        table: &CertifiedSourceTable,
    ) -> Result<Self, String> {
        BzlEvaluationContext::macro_runtime_context_with_table(identity, table).map(Self)
    }
    pub fn new(
        source_identity: BzlModuleIdentity,
        source_identities_by_filename: Arc<[(CompactString, BzlModuleSourceProvenance)]>,
    ) -> Self {
        Self(BzlEvaluationContext::macro_runtime_context(
            source_identity,
            source_identities_by_filename,
        ))
    }
}

impl BzlEvaluationContext {
    #[cfg(test)]
    pub(crate) fn new(source_label: impl Into<CompactString>) -> Self {
        let source_label = source_label.into();
        let canonical = if source_label.starts_with("@@") {
            source_label.to_string()
        } else {
            format!("@@{source_label}")
        };
        let label = CanonicalLabel::parse(&canonical)
            .expect("Bzl evaluation context requires a valid source label");
        let identity = BzlModuleIdentity {
            label,
            source: slug_build_api_v2::ModuleSourceOrigin::Workspace(PathBuf::new()),
            repository_mapping: Arc::from([]),
        };
        let mut context = Self::from_raw_sources(identity, Arc::from([]));
        context.source_label = source_label;
        context
    }

    #[cfg(test)]
    pub(crate) fn from_identity(source_identity: BzlModuleIdentity) -> Self {
        let label = source_identity.label.to_string().into();
        let mut context = Self::from_raw_sources(source_identity, Arc::from([]));
        context.source_label = label;
        context
    }

    pub(crate) fn from_manifest(manifest: &BzlLoadManifest) -> Self {
        Self::from_raw_sources(manifest.root.clone(), manifest_starlark_sources(manifest))
    }

    pub(crate) fn from_source_context(
        context: &crate::BzlModuleSourceContext,
    ) -> Result<Self, String> {
        Self::from_effective_context(context)
    }

    pub(crate) fn from_evaluator<'a>(eval: &'a Evaluator<'_, '_, '_>) -> anyhow::Result<&'a Self> {
        eval.extra
            .and_then(|extra| {
                extra.downcast_ref::<Self>().or_else(|| {
                    extra
                        .downcast_ref::<TransitionEvaluationContext>()
                        .map(|context| &context.0)
                        .or_else(|| {
                            extra
                                .downcast_ref::<crate::package::MacroEvaluationContext<'_>>()
                                .map(crate::package::MacroEvaluationContext::bzl)
                        })
                        .or_else(|| {
                            extra
                                .downcast_ref::<crate::repository_rule_context::RepositoryRuleInvocationState>()
                                .map(crate::repository_rule_context::RepositoryRuleInvocationState::bzl)
                        })
                })
            })
            .ok_or_else(|| anyhow::anyhow!("operation may only be called in a .bzl module"))
    }

    pub(crate) fn source_label(&self) -> &str {
        &self.source_label
    }

    pub(crate) fn source_identity(&self) -> &BzlModuleIdentity {
        &self.source_identity
    }

    pub(crate) fn set_bzl_load_visibility(
        &self,
        visibility: BzlLoadVisibility,
    ) -> anyhow::Result<()> {
        let mut declaration = self.bzl_load_visibility.borrow_mut();
        if declaration.is_some() {
            anyhow::bail!("load visibility may not be set more than once");
        }
        *declaration = Some(visibility);
        Ok(())
    }

    pub(crate) fn ensure_bzl_load_visibility_unset(&self) -> anyhow::Result<()> {
        if self.bzl_load_visibility.borrow().is_some() {
            anyhow::bail!("load visibility may not be set more than once");
        }
        Ok(())
    }

    pub(crate) fn bzl_load_visibility(&self) -> BzlLoadVisibility {
        self.bzl_load_visibility.borrow().dupe().unwrap_or_default()
    }

    pub(crate) fn source_identity_for_call<'v>(
        &self,
        eval: &Evaluator<'v, '_, '_>,
    ) -> anyhow::Result<&'v BzlModuleIdentity> {
        let data = eval
            .native_call_defining_module_client_data()
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "source-sensitive builtin requires actual defining .bzl module provenance"
                )
            })?;
        if !self.source_table.raw().is_empty() {
            return crate::starlark_label::validate_defining_module_source(
                data,
                self.source_table.raw().provenance(),
            );
        }
        crate::starlark_label::defining_module_identity(data).ok_or_else(|| {
            anyhow::anyhow!(
                "source-sensitive builtin requires actual defining .bzl module provenance"
            )
        })
    }

    pub(crate) fn macro_runtime_context(
        source_identity: BzlModuleIdentity,
        source_identities_by_filename: Arc<[(CompactString, BzlModuleSourceProvenance)]>,
    ) -> Self {
        Self::from_raw_sources(source_identity, source_identities_by_filename)
    }

    pub(crate) fn source_identities_by_filename(&self) -> &crate::SourceTableRows {
        self.source_table.raw()
    }

    pub(crate) fn source_label_for_call(
        &self,
        eval: &Evaluator<'_, '_, '_>,
    ) -> anyhow::Result<CanonicalLabel> {
        Ok(self.source_identity_for_call(eval)?.label.clone())
    }
}

/// Loading-time provider constructor. `export_as` establishes its structural
/// identity before the containing module may freeze.
#[derive(Debug, ProvidesStaticType, NoSerialize, Allocative, Trace)]
pub struct UserProviderCallable {
    source_label: CompactString,
    schema: UserProviderSchema,
    #[allocative(skip)]
    id: OnceCell<ProviderId>,
}

#[derive(Debug, Allocative, Trace)]
enum UserProviderSchema {
    Schemaless,
    List(Arc<[CompactString]>),
    Documented(Arc<[CompactString]>),
}

impl UserProviderSchema {
    fn fields(&self) -> Option<&Arc<[CompactString]>> {
        match self {
            Self::Schemaless => None,
            Self::List(fields) | Self::Documented(fields) => Some(fields),
        }
    }
}

pub(crate) fn user_provider_from_arguments<'v>(
    doc: Option<Value<'v>>,
    fields: Option<Value<'v>>,
    init: Option<Value<'v>>,
    eval: &mut Evaluator<'v, '_, '_>,
) -> anyhow::Result<Value<'v>> {
    if doc.is_some_and(|value| !value.is_none() && value.unpack_str().is_none()) {
        anyhow::bail!("provider doc must be a string or None");
    }
    if let Some(init) = init.filter(|value| !value.is_none()) {
        if doc.and_then(Value::unpack_str).is_none() {
            anyhow::bail!("initialized provider requires a string doc");
        }
        let callable: Option<StarlarkCallable<'v>> = StarlarkCallable::unpack_value_opt(init);
        if callable.is_none() {
            anyhow::bail!("provider init must be callable");
        }
        let fields = fields.ok_or_else(|| {
            anyhow::anyhow!("initialized provider fields must be a list or dictionary")
        })?;
        let fields = if let Some(fields) = ListRef::from_value(fields) {
            provider_list_fields(fields)?
        } else if let Some(fields) = DictRef::from_value(fields) {
            provider_documented_fields(&fields)?
        } else {
            anyhow::bail!("initialized provider fields must be a list or dictionary");
        };
        return InitializedUserProviderCallable::allocate_pair(fields, init, eval);
    }
    let schema = match fields.filter(|value| !value.is_none()) {
        None => UserProviderSchema::Schemaless,
        Some(fields) if ListRef::from_value(fields).is_some() => {
            UserProviderSchema::List(provider_list_fields(ListRef::from_value(fields).unwrap())?)
        }
        Some(fields) => {
            let fields = DictRef::from_value(fields).ok_or_else(|| {
                anyhow::anyhow!("provider fields must be a list, dictionary or None")
            })?;
            UserProviderSchema::Documented(provider_documented_fields(&fields)?)
        }
    };
    Ok(eval
        .heap()
        .alloc(UserProviderCallable::from_evaluator(schema, eval)?))
}

fn provider_list_fields(fields: &ListRef<'_>) -> anyhow::Result<Arc<[CompactString]>> {
    let mut names = fields
        .iter()
        .map(|value| {
            value
                .unpack_str()
                .map(CompactString::new)
                .ok_or_else(|| anyhow::anyhow!("provider fields must be strings"))
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    names.sort_unstable();
    if names.windows(2).any(|pair| pair[0] == pair[1]) {
        anyhow::bail!("provider fields must not contain duplicates");
    }
    Ok(names.into())
}

fn provider_documented_fields(fields: &DictRef<'_>) -> anyhow::Result<Arc<[CompactString]>> {
    let mut names = Vec::with_capacity(fields.len());
    for (name, documentation) in fields.iter() {
        let name = name
            .unpack_str()
            .ok_or_else(|| anyhow::anyhow!("provider field names must be strings"))?;
        if documentation.unpack_str().is_none() {
            anyhow::bail!("provider field docs must be strings");
        }
        names.push(CompactString::new(name));
    }
    names.sort_unstable();
    Ok(names.into())
}

impl UserProviderCallable {
    fn from_evaluator(
        schema: UserProviderSchema,
        eval: &Evaluator<'_, '_, '_>,
    ) -> anyhow::Result<Self> {
        let context = BzlEvaluationContext::from_evaluator(eval)
            .map_err(|_| anyhow::anyhow!("provider() may only be called in a .bzl module"))?;
        Ok(Self {
            source_label: context.source_label.clone(),
            schema,
            id: OnceCell::new(),
        })
    }

    pub(crate) fn id(&self) -> Option<&ProviderId> {
        self.id.get()
    }
}

impl fmt::Display for UserProviderCallable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.id.get() {
            Some(id) => write!(f, "provider[{id}]"),
            None => f.write_str("provider[unbound]"),
        }
    }
}

impl Freeze for UserProviderCallable {
    type Frozen = FrozenUserProviderCallable;

    fn freeze(self, _freezer: &Freezer) -> FreezeResult<Self::Frozen> {
        let Some(id) = self.id.into_inner() else {
            return Err(FreezeError::new(
                "the result of provider() must be assigned to a top-level variable".to_owned(),
            ));
        };
        Ok(FrozenUserProviderCallable {
            id,
            schema: self.schema,
        })
    }
}

impl<'v> AllocValue<'v> for UserProviderCallable {
    fn alloc_value(self, heap: Heap<'v>) -> Value<'v> {
        heap.alloc_complex(self)
    }
}

#[starlark_value(type = "provider_callable")]
impl<'v> StarlarkValue<'v> for UserProviderCallable {
    type Canonical = FrozenUserProviderCallable;

    fn write_hash(&self, hasher: &mut StarlarkHasher) -> starlark::Result<()> {
        write_user_provider_constructor_hash(self.id.get(), hasher)
    }

    fn equals(&self, other: Value<'v>) -> starlark::Result<bool> {
        Ok(user_provider_constructor_equals(self.id.get(), other))
    }

    fn export_as(
        &self,
        variable_name: &str,
        _eval: &mut Evaluator<'v, '_, '_>,
    ) -> starlark::Result<()> {
        if self.id.get().is_none() {
            let id = ProviderId::new(self.source_label.clone(), variable_name)
                .map_err(|error| starlark::Error::new_other(anyhow::anyhow!(error.to_string())))?;
            let _ = self.id.set(id);
        }
        Ok(())
    }

    fn invoke(
        &self,
        _me: Value<'v>,
        args: &Arguments<'v, '_>,
        eval: &mut Evaluator<'v, '_, '_>,
    ) -> starlark::Result<Value<'v>> {
        let id = self.id.get().ok_or_else(unbound_provider_error)?;
        invoke_provider(id, &self.schema, args, eval)
    }
}

#[derive(Debug, ProvidesStaticType, NoSerialize, Allocative)]
pub struct FrozenUserProviderCallable {
    id: ProviderId,
    schema: UserProviderSchema,
}

starlark::starlark_simple_value!(FrozenUserProviderCallable);

impl FrozenUserProviderCallable {
    pub fn id(&self) -> &ProviderId {
        &self.id
    }
}

impl fmt::Display for FrozenUserProviderCallable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "provider[{}]", self.id)
    }
}

#[starlark_value(type = "provider_callable")]
impl<'v> StarlarkValue<'v> for FrozenUserProviderCallable {
    type Canonical = Self;

    fn write_hash(&self, hasher: &mut StarlarkHasher) -> starlark::Result<()> {
        write_user_provider_constructor_hash(Some(&self.id), hasher)
    }

    fn equals(&self, other: Value<'v>) -> starlark::Result<bool> {
        Ok(user_provider_constructor_equals(Some(&self.id), other))
    }

    fn invoke(
        &self,
        _me: Value<'v>,
        args: &Arguments<'v, '_>,
        eval: &mut Evaluator<'v, '_, '_>,
    ) -> starlark::Result<Value<'v>> {
        invoke_provider(&self.id, &self.schema, args, eval)
    }
}

#[derive(Debug, ProvidesStaticType, NoSerialize, Allocative, Trace)]
pub(crate) struct InitializedUserProviderCallable<'v> {
    source_label: CompactString,
    fields: Arc<[CompactString]>,
    init: Value<'v>,
    #[allocative(skip)]
    id: OnceCell<ProviderId>,
}
impl<'v> InitializedUserProviderCallable<'v> {
    pub(crate) fn allocate_pair(
        fields: Arc<[CompactString]>,
        init: Value<'v>,
        eval: &Evaluator<'v, '_, '_>,
    ) -> anyhow::Result<Value<'v>> {
        let context = BzlEvaluationContext::from_evaluator(eval)
            .map_err(|_| anyhow::anyhow!("provider() may only be called in a .bzl module"))?;
        let provider = eval.heap().alloc_complex(Self {
            source_label: context.source_label.clone(),
            fields,
            init,
            id: OnceCell::new(),
        });
        let raw = eval.heap().alloc_complex(InitializedProviderRawGen {
            provider,
            occurrence: slug_build_api_v2::published_value::RawProviderConstructorOccurrence::new(),
        });
        Ok(eval.heap().alloc((provider, raw)))
    }
}
impl fmt::Display for InitializedUserProviderCallable<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.id.get() {
            Some(id) => write!(f, "provider[{id}]"),
            None => f.write_str("provider[unbound]"),
        }
    }
}
impl Freeze for InitializedUserProviderCallable<'_> {
    type Frozen = FrozenInitializedUserProviderCallable;
    fn freeze(self, freezer: &Freezer) -> FreezeResult<Self::Frozen> {
        let Some(id) = self.id.into_inner() else {
            return Err(FreezeError::new(
                "the result of provider() must be assigned to a top-level variable".to_owned(),
            ));
        };
        Ok(FrozenInitializedUserProviderCallable {
            id,
            fields: self.fields,
            init: self.init.freeze(freezer)?,
        })
    }
}
#[starlark_value(type = "provider_callable")]
impl<'v> StarlarkValue<'v> for InitializedUserProviderCallable<'v> {
    type Canonical = FrozenInitializedUserProviderCallable;

    fn write_hash(&self, hasher: &mut StarlarkHasher) -> starlark::Result<()> {
        write_user_provider_constructor_hash(self.id.get(), hasher)
    }

    fn equals(&self, other: Value<'v>) -> starlark::Result<bool> {
        Ok(user_provider_constructor_equals(self.id.get(), other))
    }

    fn export_as(
        &self,
        variable_name: &str,
        _eval: &mut Evaluator<'v, '_, '_>,
    ) -> starlark::Result<()> {
        if self.id.get().is_none() {
            let id = ProviderId::new(self.source_label.clone(), variable_name)
                .map_err(|error| starlark::Error::new_other(anyhow::anyhow!(error.to_string())))?;
            let _ = self.id.set(id);
        }
        Ok(())
    }
    fn invoke(
        &self,
        _me: Value<'v>,
        args: &Arguments<'v, '_>,
        eval: &mut Evaluator<'v, '_, '_>,
    ) -> starlark::Result<Value<'v>> {
        let id = self.id.get().ok_or_else(unbound_provider_error)?;
        invoke_initialized_provider(id, &self.fields, self.init, args, eval)
    }
}
#[derive(Debug, ProvidesStaticType, NoSerialize, Allocative)]
pub(crate) struct FrozenInitializedUserProviderCallable {
    id: ProviderId,
    fields: Arc<[CompactString]>,
    init: FrozenValue,
}
starlark::starlark_simple_value!(FrozenInitializedUserProviderCallable);
impl fmt::Display for FrozenInitializedUserProviderCallable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "provider[{}]", self.id)
    }
}
#[starlark_value(type = "provider_callable")]
impl<'v> StarlarkValue<'v> for FrozenInitializedUserProviderCallable {
    type Canonical = Self;

    fn write_hash(&self, hasher: &mut StarlarkHasher) -> starlark::Result<()> {
        write_user_provider_constructor_hash(Some(&self.id), hasher)
    }

    fn equals(&self, other: Value<'v>) -> starlark::Result<bool> {
        Ok(user_provider_constructor_equals(Some(&self.id), other))
    }

    fn invoke(
        &self,
        _me: Value<'v>,
        args: &Arguments<'v, '_>,
        eval: &mut Evaluator<'v, '_, '_>,
    ) -> starlark::Result<Value<'v>> {
        invoke_initialized_provider(&self.id, &self.fields, self.init.to_value(), args, eval)
    }
}
/// Allocation-free inspection of actual provider constructor values.
#[derive(Debug, Clone, Copy)]
pub enum ProviderSchemaRef<'a> {
    Schemaless,
    List(&'a Arc<[CompactString]>),
    Documented(&'a Arc<[CompactString]>),
    Initialized(&'a Arc<[CompactString]>),
}
#[derive(Debug, Clone, Copy)]
pub enum ProviderConstructorView<'v> {
    Constructor {
        id: Option<&'v ProviderId>,
        schema: ProviderSchemaRef<'v>,
        init: Option<Value<'v>>,
    },
    Raw {
        provider: Value<'v>,
        occurrence: &'v slug_build_api_v2::published_value::RawProviderConstructorOccurrence,
    },
}
pub fn provider_constructor_view<'v>(value: Value<'v>) -> Option<ProviderConstructorView<'v>> {
    fn schema(s: &UserProviderSchema) -> ProviderSchemaRef<'_> {
        match s {
            UserProviderSchema::Schemaless => ProviderSchemaRef::Schemaless,
            UserProviderSchema::List(fields) => ProviderSchemaRef::List(fields),
            UserProviderSchema::Documented(fields) => ProviderSchemaRef::Documented(fields),
        }
    }
    if let Some(v) = value.downcast_ref::<UserProviderCallable>() {
        return Some(ProviderConstructorView::Constructor {
            id: v.id.get(),
            schema: schema(&v.schema),
            init: None,
        });
    }
    if let Some(v) = FrozenUserProviderCallable::from_value(value) {
        return Some(ProviderConstructorView::Constructor {
            id: Some(&v.id),
            schema: schema(&v.schema),
            init: None,
        });
    }
    if let Some(v) = value.downcast_ref::<InitializedUserProviderCallable>() {
        return Some(ProviderConstructorView::Constructor {
            id: v.id.get(),
            schema: ProviderSchemaRef::Initialized(&v.fields),
            init: Some(v.init),
        });
    }
    if let Some(v) = FrozenInitializedUserProviderCallable::from_value(value) {
        return Some(ProviderConstructorView::Constructor {
            id: Some(&v.id),
            schema: ProviderSchemaRef::Initialized(&v.fields),
            init: Some(v.init.to_value()),
        });
    }
    match InitializedProviderRaw::from_value(value)? {
        starlark::__macro_refs::Either::Left(v) => Some(ProviderConstructorView::Raw {
            provider: v.provider,
            occurrence: &v.occurrence,
        }),
        starlark::__macro_refs::Either::Right(v) => Some(ProviderConstructorView::Raw {
            provider: v.provider.to_value(),
            occurrence: &v.occurrence,
        }),
    }
}

/// The existing exported key is shared by live/frozen and initialized/plain
/// constructors; an unexported constructor has no dictionary-key identity.
fn user_provider_constructor_id(value: Value<'_>) -> Option<&ProviderId> {
    if let Some(callable) = value.downcast_ref::<UserProviderCallable>() {
        return callable.id.get();
    }
    if let Some(callable) = FrozenUserProviderCallable::from_value(value) {
        return Some(&callable.id);
    }
    if let Some(callable) = value.downcast_ref::<InitializedUserProviderCallable>() {
        return callable.id.get();
    }
    FrozenInitializedUserProviderCallable::from_value(value).map(|callable| &callable.id)
}

fn user_provider_constructor_equals(id: Option<&ProviderId>, other: Value<'_>) -> bool {
    id.zip(user_provider_constructor_id(other))
        .is_some_and(|(left, right)| left == right)
}

fn write_user_provider_constructor_hash(
    id: Option<&ProviderId>,
    hasher: &mut StarlarkHasher,
) -> starlark::Result<()> {
    let id =
        id.ok_or_else(|| starlark::Error::new_other(anyhow::anyhow!("unhashable type: Provider")))?;
    id.hash(hasher);
    Ok(())
}

fn unbound_provider_error() -> starlark::Error {
    let message = "the result of provider() must be assigned before it can be called";
    starlark::Error::new_other(anyhow::anyhow!(message))
}
#[derive(Debug, Trace, Freeze, ProvidesStaticType, NoSerialize, Allocative)]
struct InitializedProviderRawGen<V> {
    provider: V,
    #[trace(unsafe_ignore)]
    #[freeze(identity)]
    occurrence: slug_build_api_v2::published_value::RawProviderConstructorOccurrence,
}
type InitializedProviderRaw<'v> = InitializedProviderRawGen<Value<'v>>;
type FrozenInitializedProviderRaw = InitializedProviderRawGen<FrozenValue>;
starlark::starlark_complex_values!(InitializedProviderRaw);
impl<V> fmt::Display for InitializedProviderRawGen<V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<raw constructor>")
    }
}
#[starlark_value(type = "function")]
impl<'v, V: ValueLike<'v>> StarlarkValue<'v> for InitializedProviderRawGen<V>
where
    Self: ProvidesStaticType<'v>,
{
    type Canonical = FrozenInitializedProviderRaw;

    fn write_hash(&self, _hasher: &mut StarlarkHasher) -> starlark::Result<()> {
        Err(starlark::Error::new_other(anyhow::anyhow!(
            "unhashable type: RawConstructor"
        )))
    }

    fn invoke(
        &self,
        _me: Value<'v>,
        args: &Arguments<'v, '_>,
        eval: &mut Evaluator<'v, '_, '_>,
    ) -> starlark::Result<Value<'v>> {
        let provider = self.provider.to_value();
        if let Some(provider) = provider.downcast_ref::<InitializedUserProviderCallable>() {
            let id = provider.id.get().ok_or_else(unbound_provider_error)?;
            invoke_initialized_raw(id, &provider.fields, args, eval)
        } else {
            let provider = provider
                .downcast_ref::<FrozenInitializedUserProviderCallable>()
                .expect("raw constructor retains its provider callable");
            invoke_initialized_raw(&provider.id, &provider.fields, args, eval)
        }
    }
}
#[derive(Debug, Trace, Freeze, Allocative)]
enum LoadingProviderFieldsGen<V> {
    Schemaful {
        #[trace(unsafe_ignore)]
        #[freeze(identity)]
        schema: Arc<[CompactString]>,
        values: SmallMap<u32, V>,
        field_mask: u64,
    },
    Schemaless(SchemalessLoadingFieldsGen<V>),
}
#[derive(Debug, Trace, Freeze, Allocative)]
struct SchemalessLoadingFieldsGen<V> {
    #[trace(unsafe_ignore)]
    #[freeze(identity)]
    names: Arc<[CompactString]>,
    values: Vec<V>,
    // Materialized providers use compact named storage regardless of their
    // original declaration kind. Preserve that kind for native typed wrappers.
    has_schema: bool,
}
#[derive(Debug, Trace, Freeze, ProvidesStaticType, NoSerialize, Allocative)]
pub(crate) struct LoadingStarlarkUserProviderGen<V> {
    #[trace(unsafe_ignore)]
    #[freeze(identity)]
    id: ProviderId,
    fields: LoadingProviderFieldsGen<V>,
}
pub(crate) type LoadingStarlarkUserProvider<'v> = LoadingStarlarkUserProviderGen<Value<'v>>;
type FrozenLoadingStarlarkUserProvider = LoadingStarlarkUserProviderGen<FrozenValue>;
starlark::starlark_complex_values!(LoadingStarlarkUserProvider);

fn loading_provider_fields<'v, V: ValueLike<'v>>(
    provider: &LoadingStarlarkUserProviderGen<V>,
) -> Vec<(CompactString, Value<'v>)> {
    let mut fields = match &provider.fields {
        LoadingProviderFieldsGen::Schemaful { schema, values, .. } => values
            .iter()
            .map(|(index, value)| (schema[*index as usize].clone(), value.to_value()))
            .collect::<Vec<_>>(),
        LoadingProviderFieldsGen::Schemaless(values) => values
            .names
            .iter()
            .cloned()
            .zip(values.values.iter().map(|value| value.to_value()))
            .collect(),
    };
    fields.sort_by(|left, right| left.0.cmp(&right.0));
    fields
}

#[cfg(test)]
pub(crate) fn loading_provider_id(value: Value<'_>) -> Option<ProviderId> {
    match LoadingStarlarkUserProvider::from_value(value)? {
        starlark::__macro_refs::Either::Left(provider) => Some(provider.id.dupe()),
        starlark::__macro_refs::Either::Right(provider) => Some(provider.id.dupe()),
    }
}

pub fn starlark_user_provider_fields<'v>(
    value: Value<'v>,
) -> Option<(ProviderId, Vec<(CompactString, Value<'v>)>)> {
    match LoadingStarlarkUserProvider::from_value(value)? {
        starlark::__macro_refs::Either::Left(provider) => {
            Some((provider.id.dupe(), loading_provider_fields(provider)))
        }
        starlark::__macro_refs::Either::Right(provider) => {
            Some((provider.id.dupe(), loading_provider_fields(provider)))
        }
    }
}

/// Visit actual provider fields without cloning names or collecting field values.
/// The caller controls its budget and may stop immediately with an error. The
/// ordinary borrowed row order is suitable for preflight, not canonical output.
pub fn visit_starlark_provider_fields<'v>(
    value: Value<'v>,
    visitor: &mut dyn FnMut(&'v str, Value<'v>) -> Result<(), String>,
) -> Result<bool, String> {
    fn user<'v, V: ValueLike<'v>>(
        provider: &'v LoadingStarlarkUserProviderGen<V>,
        visitor: &mut dyn FnMut(&'v str, Value<'v>) -> Result<(), String>,
    ) -> Result<(), String> {
        match &provider.fields {
            LoadingProviderFieldsGen::Schemaful { schema, values, .. } => {
                for (index, value) in values.iter() {
                    let name = schema
                        .get(*index as usize)
                        .ok_or("invalid provider schema index")?;
                    visitor(name.as_str(), value.to_value())?;
                }
            }
            LoadingProviderFieldsGen::Schemaless(fields) => {
                for (name, value) in fields.names.iter().zip(&fields.values) {
                    visitor(name.as_str(), value.to_value())?;
                }
            }
        }
        Ok(())
    }
    fn toolchain<'v, V: ValueLike<'v>>(
        provider: &'v StarlarkToolchainInfoGen<V>,
        visitor: &mut dyn FnMut(&'v str, Value<'v>) -> Result<(), String>,
    ) -> Result<(), String> {
        for (name, value) in provider.names.iter().zip(&provider.values) {
            visitor(name.as_str(), value.to_value())?;
        }
        Ok(())
    }
    if let Some(provider) = LoadingStarlarkUserProvider::from_value(value) {
        match provider {
            starlark::__macro_refs::Either::Left(provider) => user(provider, visitor)?,
            starlark::__macro_refs::Either::Right(provider) => user(provider, visitor)?,
        }
        return Ok(true);
    }
    if let Some(provider) = StarlarkToolchainInfo::from_value(value) {
        match provider {
            starlark::__macro_refs::Either::Left(provider) => toolchain(provider, visitor)?,
            starlark::__macro_refs::Either::Right(provider) => toolchain(provider, visitor)?,
        }
        return Ok(true);
    }
    StarlarkOutputGroupInfo::visit_fields(value, visitor)
}

/// Borrow frozen user fields keyed by their exact published slot when the
/// published row kept their schema backing and present-field mask.
#[doc(hidden)]
pub fn indexed_frozen_published_provider_fields<'v>(
    value: Value<'v>,
    row: &PublishedProvider,
) -> Result<
    Option<impl Iterator<Item = Result<(usize, Value<'v>), &'static str>> + use<'v>>,
    &'static str,
> {
    const INVALID: &str = "original provider indexed fields changed during freeze";
    let Some(Either::Right(provider)) = LoadingStarlarkUserProvider::from_value(value) else {
        return Ok(None);
    };
    let LoadingProviderFieldsGen::Schemaful {
        schema,
        values,
        field_mask,
    } = &provider.fields
    else {
        return Ok(None);
    };
    let selection = if values.len() == schema.len() {
        None
    } else {
        let Some(mask) =
            NonZeroU64::new(*field_mask).filter(|_| schema.len() <= u64::BITS as usize)
        else {
            return Ok(None);
        };
        Some(mask)
    };
    if !row.shares_user_schema_storage(&provider.id, schema, selection) {
        return Ok(None);
    }
    if !row.has_schema || row.names.len() != values.len() {
        return Err(INVALID);
    }
    let width = schema.len();
    Ok(Some(values.iter().map(move |(&index, child)| {
        let index = index as usize;
        if index >= width {
            return Err(INVALID);
        }
        let slot = match selection {
            None => index,
            Some(mask) => {
                let bit = 1 << index;
                if mask.get() & bit == 0 {
                    return Err(INVALID);
                }
                (mask.get() & (bit - 1)).count_ones() as usize
            }
        };
        Ok((slot, child.to_value()))
    })))
}

/// ToolchainInfo constructors store parallel fields in sorted order and freeze
/// retains the names allocation. Borrow numeric slots only for this exact row.
#[doc(hidden)]
pub fn ordered_frozen_toolchain_fields<'v>(
    value: Value<'v>,
    row: &PublishedProvider,
) -> Result<Option<&'v [FrozenValue]>, &'static str> {
    let Some(Either::Right(provider)) = StarlarkToolchainInfo::from_value(value) else {
        return Ok(None);
    };
    if !matches!(
        row.identity,
        slug_build_api_v2::published_value::PublishedProviderIdentity::Builtin(
            PublishedBuiltinProviderId::ToolchainInfo
        )
    ) || !row.names.shares_ordered_storage(&provider.names) {
        return Ok(None);
    }
    if row.has_schema || provider.names.len() != provider.values.len() {
        return Err("original ToolchainInfo fields changed during freeze");
    }
    Ok(Some(&provider.values))
}

/// Borrowed actual provider instance identity and field count.
pub enum ProviderInstanceIdentityRef<'v> {
    User(&'v ProviderId),
    Builtin(PublishedBuiltinProviderId),
}
pub struct ProviderInstanceHeader<'v> {
    pub identity: ProviderInstanceIdentityRef<'v>,
    pub has_schema: bool,
    pub len: usize,
    /// The source allocation is complete when it contains exactly the fields
    /// present on this instance. Its consumer must preserve its own order.
    pub field_names: Option<&'v Arc<[CompactString]>>,
    /// An incomplete instance can retain the declared order with a compact mask.
    pub field_selection: Option<(&'v Arc<[CompactString]>, std::num::NonZeroU64)>,
}
pub fn provider_instance_header(value: Value<'_>) -> Option<ProviderInstanceHeader<'_>> {
    fn user<V>(v: &LoadingStarlarkUserProviderGen<V>) -> ProviderInstanceHeader<'_> {
        let (has_schema, len, field_names, field_selection) = match &v.fields {
            LoadingProviderFieldsGen::Schemaful {
                schema,
                values,
                field_mask,
            } => {
                let complete = values.len() == schema.len();
                let selection = std::num::NonZeroU64::new(*field_mask)
                    .filter(|_| !complete)
                    .map(|mask| (schema, mask));
                (true, values.len(), complete.then_some(schema), selection)
            }
            LoadingProviderFieldsGen::Schemaless(fields) => (
                fields.has_schema,
                fields.values.len(),
                Some(&fields.names),
                None,
            ),
        };
        ProviderInstanceHeader {
            identity: ProviderInstanceIdentityRef::User(&v.id),
            has_schema,
            len,
            field_names,
            field_selection,
        }
    }
    if let Some(v) = LoadingStarlarkUserProvider::from_value(value) {
        return Some(match v {
            starlark::__macro_refs::Either::Left(v) => user(v),
            starlark::__macro_refs::Either::Right(v) => user(v),
        });
    }
    if let Some(provider) = StarlarkToolchainInfo::from_value(value) {
        let field_names = match provider {
            starlark::__macro_refs::Either::Left(v) => &v.names,
            starlark::__macro_refs::Either::Right(v) => &v.names,
        };
        return Some(ProviderInstanceHeader {
            identity: ProviderInstanceIdentityRef::Builtin(
                PublishedBuiltinProviderId::ToolchainInfo,
            ),
            has_schema: false,
            len: field_names.len(),
            field_names: Some(field_names),
            field_selection: None,
        });
    }
    Some(ProviderInstanceHeader {
        identity: ProviderInstanceIdentityRef::Builtin(PublishedBuiltinProviderId::OutputGroupInfo),
        has_schema: false,
        len: StarlarkOutputGroupInfo::field_count(value)?,
        field_names: None,
        field_selection: None,
    })
}

pub fn starlark_user_provider_has_schema(value: Value<'_>) -> Option<bool> {
    fn has_schema<V>(fields: &LoadingProviderFieldsGen<V>) -> bool {
        match fields {
            LoadingProviderFieldsGen::Schemaful { .. } => true,
            LoadingProviderFieldsGen::Schemaless(fields) => fields.has_schema,
        }
    }
    match LoadingStarlarkUserProvider::from_value(value)? {
        starlark::__macro_refs::Either::Left(provider) => Some(has_schema(&provider.fields)),
        starlark::__macro_refs::Either::Right(provider) => Some(has_schema(&provider.fields)),
    }
}

pub fn alloc_starlark_user_provider(
    heap: &starlark::values::FrozenHeap,
    id: ProviderId,
    has_schema: bool,
    fields: impl IntoIterator<Item = (CompactString, FrozenValue)>,
) -> FrozenValue {
    let mut fields = fields.into_iter().collect::<SmallMap<_, _>>();
    fields.sort_keys();
    let (names, values): (Vec<_>, Vec<_>) = fields.into_iter().unzip();
    heap.alloc(LoadingStarlarkUserProviderGen {
        id,
        fields: LoadingProviderFieldsGen::Schemaless(SchemalessLoadingFieldsGen {
            names: names.into(),
            values,
            has_schema,
        }),
    })
}

/// Rebuild a native user provider from its borrowed canonical field order.
/// The caller admits each projected value and attaches any foreign frozen
/// owners. An occurrence with an original must use that original instead.
pub fn alloc_budgeted_starlark_user_provider<E: From<ExecutionLimit>>(
    heap: &FrozenHeap,
    budget: &ExecutionBudget,
    occurrence: &ProviderOccurrence,
    materialize: impl FnMut(&AnalysisValue) -> Result<FrozenValue, E>,
) -> Result<FrozenValue, E> {
    budget.charge(1, 0)?;
    let Some(id) = occurrence
        .identity()
        .user_id()
        .filter(|_| occurrence.original_origin().is_none())
    else {
        return Err(budget
            .refuse(ExecutionLimit::UnsupportedOperation {
                operation: "provider materialization",
                value_type: occurrence.value_type().as_str(),
            })
            .into());
    };

    let (names, values) = budgeted_native_fields(budget, occurrence.fields().iter(), materialize)?;
    Ok(
        heap.alloc_budgeted_simple(budget, || LoadingStarlarkUserProviderGen {
            id: id.dupe(),
            fields: LoadingProviderFieldsGen::Schemaless(SchemalessLoadingFieldsGen {
                names: names.into(),
                values,
                has_schema: occurrence.has_schema(),
            }),
        })?,
    )
}

fn budgeted_native_fields<'a, T: 'a, E: From<ExecutionLimit>>(
    budget: &ExecutionBudget,
    fields: impl ExactSizeIterator<Item = (&'a CompactString, &'a T)>,
    mut materialize: impl FnMut(&'a T) -> Result<FrozenValue, E>,
) -> Result<(Vec<CompactString>, Vec<FrozenValue>), E> {
    let count = fields.len();
    let overflow = || budget.refuse(ExecutionLimit::AllocationBytes);
    let names_layout = Layout::array::<CompactString>(count).map_err(|_| overflow())?;
    // The existing Arc slice backing uses two atomic counters before its data.
    let names_arc_bytes = Layout::new::<[AtomicUsize; 2]>()
        .extend(names_layout)
        .map_err(|_| overflow())?
        .0
        .pad_to_align()
        .size();
    let work = count
        .checked_mul(2)
        .ok_or_else(|| budget.refuse(ExecutionLimit::Work))?;
    // One pass over the source and one move from the name vector into its Arc.
    budget.charge(work, names_arc_bytes)?;
    let mut names = Vec::new();
    let mut values = Vec::new();
    budget.reserve_vec(&mut names, count)?;
    budget.reserve_vec(&mut values, count)?;
    for (name, value) in fields {
        names.push(copy_budgeted_compact_str(budget, name.as_str())?);
        values.push(materialize(value)?);
    }
    Ok((names, values))
}

/// Copy a borrowed spelling into compact storage after admitting fresh bytes
/// and copy work. The retained source's spare capacity is irrelevant.
pub fn copy_budgeted_compact_str(
    budget: &ExecutionBudget,
    text: &str,
) -> Result<CompactString, ExecutionLimit> {
    let bytes = compact_str_copy_bytes(text.len())
        .ok_or_else(|| budget.refuse(ExecutionLimit::AllocationBytes))?;
    budget.charge(1, bytes)?;
    budget.charge_text_work(text.len())?;
    CompactString::try_new(text).map_err(|_| budget.refuse(ExecutionLimit::AllocationFailed))
}

fn compact_str_copy_bytes(len: usize) -> Option<usize> {
    // CompactString 0.8.2 keeps short strings inline. A fresh long string
    // uses at least one word more than that size and can store capacity in
    // a heap header on 32-bit targets.
    let inline = size_of::<CompactString>();
    if len <= inline {
        return Some(0);
    }
    let capacity = len.max(inline + size_of::<usize>());
    let max_encoded_capacity = (usize::MAX >> 8) - 1;
    if capacity <= max_encoded_capacity {
        Some(capacity)
    } else if usize::BITS == 32 {
        Layout::new::<usize>()
            .extend(Layout::array::<u8>(capacity).ok()?)
            .ok()
            .map(|(layout, _)| layout.pad_to_align().size())
    } else {
        None
    }
}

impl<V> fmt::Display for LoadingStarlarkUserProviderGen<V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}(...)", self.id.exported_name())
    }
}
#[starlark_value(type = "struct")]
impl<'v, V: ValueLike<'v>> StarlarkValue<'v> for LoadingStarlarkUserProviderGen<V>
where
    Self: ProvidesStaticType<'v>,
{
    type Canonical = FrozenLoadingStarlarkUserProvider;

    fn equals(&self, other: Value<'v>) -> starlark::Result<bool> {
        let Some((other_id, other_fields)) = starlark_user_provider_fields(other) else {
            return Ok(false);
        };
        if self.id != other_id {
            return Ok(false);
        }
        let fields = loading_provider_fields(self);
        if fields.len() != other_fields.len() {
            return Ok(false);
        }
        for ((name, value), (other_name, other_value)) in fields.iter().zip(&other_fields) {
            if name != other_name || !value.equals(*other_value)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn equals_none_bounded(&self) -> Option<bool> {
        // Ordinary equality rejects a non-provider before inspecting fields.
        Some(false)
    }

    fn write_hash(&self, hasher: &mut StarlarkHasher) -> starlark::Result<()> {
        if !self.is_structurally_immutable() {
            return Err(starlark::Error::new_other(anyhow::anyhow!(
                "unhashable type: provider"
            )));
        }
        self.write_structural_hash(hasher)
    }

    fn provide(&'v self, demand: &mut Demand<'_, 'v>) {
        demand.provide_value::<&dyn StarlarkStructuralValue>(self);
    }

    fn get_attr(&self, attribute: &str, _heap: Heap<'v>) -> Option<Value<'v>> {
        match &self.fields {
            LoadingProviderFieldsGen::Schemaful { schema, values, .. } => {
                let index = schema
                    .iter()
                    .position(|field| field.as_str() == attribute)?
                    as u32;
                values.get(&index).map(|value| value.to_value())
            }
            LoadingProviderFieldsGen::Schemaless(values) => {
                let index = values
                    .names
                    .iter()
                    .position(|name| name.as_str() == attribute)?;
                Some(values.values[index].to_value())
            }
        }
    }

    fn get_attr_bounded(
        &self,
        attribute: &str,
        _heap: Heap<'v>,
        budget: &ExecutionBudget,
    ) -> starlark::Result<Option<Value<'v>>> {
        let matches = |name: &str| -> Result<bool, ExecutionLimit> {
            if name.len() != attribute.len() {
                return Ok(false);
            }
            budget.charge_text_work(name.len())?;
            Ok(name == attribute)
        };
        match &self.fields {
            LoadingProviderFieldsGen::Schemaful { schema, values, .. } => {
                // Walk retained values so unset declarations do not require a map probe.
                for (index, value) in values.iter() {
                    budget.charge(1, 0)?;
                    if matches(schema[*index as usize].as_str())? {
                        return Ok(Some(value.to_value()));
                    }
                }
            }
            LoadingProviderFieldsGen::Schemaless(fields) => {
                for (name, value) in fields.names.iter().zip(&fields.values) {
                    budget.charge(1, 0)?;
                    if matches(name.as_str())? {
                        return Ok(Some(value.to_value()));
                    }
                }
            }
        }
        Ok(None)
    }

    fn dir_attr(&self) -> Vec<String> {
        loading_provider_fields(self)
            .into_iter()
            .map(|(name, _)| name.to_string())
            .collect()
    }
}

impl<'v, V: ValueLike<'v>> StarlarkStructuralValue for LoadingStarlarkUserProviderGen<V> {
    fn is_structurally_immutable(&self) -> bool {
        loading_provider_fields(self)
            .iter()
            .all(|(_, value)| starlark_structural_is_immutable(*value))
    }

    fn write_structural_hash(&self, hasher: &mut StarlarkHasher) -> starlark::Result<()> {
        self.id.hash(hasher);
        for (name, value) in loading_provider_fields(self) {
            name.hash(hasher);
            write_starlark_structural_hash(value, hasher)?;
        }
        Ok(())
    }
}
fn invoke_initialized_provider<'v>(
    id: &ProviderId,
    fields: &Arc<[CompactString]>,
    init: Value<'v>,
    args: &Arguments<'v, '_>,
    eval: &mut Evaluator<'v, '_, '_>,
) -> starlark::Result<Value<'v>> {
    let positions = args.positions(eval.heap())?.collect::<Vec<_>>();
    let kwargs = eval.heap().alloc(args.names_map()?);
    let initialized = init.invoke_pos_kwargs(&positions, Some(kwargs), eval)?;
    let values = DictRef::from_value(initialized).ok_or_else(|| {
        starlark::Error::new_other(anyhow::anyhow!(
            "provider init must return a dictionary, got {}",
            initialized.get_type()
        ))
    })?;
    let provider = allocate_schemaful_loading_provider(id, fields, values.iter(), eval)?;
    Ok(provider)
}
fn invoke_initialized_raw<'v>(
    id: &ProviderId,
    fields: &Arc<[CompactString]>,
    args: &Arguments<'v, '_>,
    eval: &mut Evaluator<'v, '_, '_>,
) -> starlark::Result<Value<'v>> {
    args.no_positional_args(eval.heap())?;
    let values = args.names_map()?;
    allocate_schemaful_loading_provider(
        id,
        fields,
        values.iter().map(|(name, value)| (name.to_value(), *value)),
        eval,
    )
}
fn allocate_schemaful_loading_provider<'v>(
    id: &ProviderId,
    fields: &Arc<[CompactString]>,
    values: impl IntoIterator<Item = (Value<'v>, Value<'v>)>,
    eval: &Evaluator<'v, '_, '_>,
) -> starlark::Result<Value<'v>> {
    let mut retained = SmallMap::new();
    let mut field_mask = 0;
    let fits_mask = fields.len() <= u64::BITS as usize;
    for (name, value) in values {
        let name = name.unpack_str().ok_or_else(|| {
            starlark::Error::new_other(anyhow::anyhow!("provider field keys must be strings"))
        })?;
        let Some(index) = fields.iter().position(|field| field.as_str() == name) else {
            return Err(starlark::Error::new_other(anyhow::anyhow!(
                "provider {} received unknown field `{name}`",
                id
            )));
        };
        if fits_mask {
            field_mask |= 1 << index;
        }
        retained.insert(index as u32, value);
    }
    Ok(eval.heap().alloc_complex(LoadingStarlarkUserProviderGen {
        id: id.dupe(),
        fields: LoadingProviderFieldsGen::Schemaful {
            schema: fields.dupe(),
            values: retained,
            field_mask,
        },
    }))
}
fn invoke_provider<'v>(
    id: &ProviderId,
    schema: &UserProviderSchema,
    args: &Arguments<'v, '_>,
    eval: &mut Evaluator<'v, '_, '_>,
) -> starlark::Result<Value<'v>> {
    args.no_positional_args(eval.heap())?;
    let names = args.names_map()?;
    if let Some(fields) = schema.fields() {
        for name in names.keys() {
            if !fields.iter().any(|field| field.as_str() == name.as_str()) {
                return Err(starlark::Error::new_other(anyhow::anyhow!(
                    "provider {} received unknown field `{}`",
                    id,
                    name
                )));
            }
        }
        return allocate_schemaful_loading_provider(
            id,
            fields,
            names.iter().map(|(name, value)| (name.to_value(), *value)),
            eval,
        );
    }
    let field_names = names
        .keys()
        .map(|name| CompactString::new(name.as_str()))
        .collect::<Vec<_>>();
    let values = names.values().copied().collect();
    Ok(eval.heap().alloc_complex(LoadingStarlarkUserProviderGen {
        id: id.dupe(),
        fields: LoadingProviderFieldsGen::Schemaless(SchemalessLoadingFieldsGen {
            names: field_names.into(),
            values,
            has_schema: false,
        }),
    }))
}

#[derive(Debug, Clone, Trace, Freeze, Allocative)]
pub enum StarlarkDepsetSuccessorGen<V> {
    Direct(V),
    Transitive(V),
}

#[derive(Debug, Trace, ProvidesStaticType, NoSerialize, Allocative)]
pub struct StarlarkDepsetGen<V> {
    #[trace(unsafe_ignore)]
    order: DepsetOrder,
    #[trace(unsafe_ignore)]
    evaluator_successors: bool,
    #[trace(unsafe_ignore)]
    element_type: Option<CompactString>,
    #[trace(unsafe_ignore)]
    occurrence: AnalysisDepsetOccurrence,
    #[trace(unsafe_ignore)]
    retained: Option<AnalysisDepset>,
    #[trace(unsafe_ignore)]
    depth: usize,
    successors: Vec<StarlarkDepsetSuccessorGen<V>>,
}

const _: () = assert!(
    std::mem::size_of::<StarlarkDepset<'static>>()
        == std::mem::size_of::<(
            DepsetOrder,
            Option<CompactString>,
            AnalysisDepsetOccurrence,
            Option<AnalysisDepset>,
            usize,
            Vec<StarlarkDepsetSuccessorGen<Value<'static>>>,
        )>()
);

pub type StarlarkDepset<'v> = StarlarkDepsetGen<Value<'v>>;
type FrozenStarlarkDepset = StarlarkDepsetGen<FrozenValue>;
starlark::starlark_complex_values!(StarlarkDepset);

type BorrowedDepsetSuccessors<'v> = Either<
    &'v [StarlarkDepsetSuccessorGen<Value<'v>>],
    &'v [StarlarkDepsetSuccessorGen<FrozenValue>],
>;

/// Actual heap-owned depset metadata and successors, borrowed through the
/// original value. Frozen and mutable wrappers preserve the same edge order.
pub struct StarlarkDepsetView<'v> {
    pub order: DepsetOrder,
    pub occurrence: &'v AnalysisDepsetOccurrence,
    pub retained: Option<&'v AnalysisDepset>,
    pub depth: usize,
    element_type: Option<&'v CompactString>,
    successors: BorrowedDepsetSuccessors<'v>,
}

fn borrow_depset_successor<'v, V: ValueLike<'v>>(
    successor: &StarlarkDepsetSuccessorGen<V>,
) -> StarlarkDepsetSuccessorGen<Value<'v>> {
    match successor {
        StarlarkDepsetSuccessorGen::Direct(value) => {
            StarlarkDepsetSuccessorGen::Direct(value.to_value())
        }
        StarlarkDepsetSuccessorGen::Transitive(value) => {
            StarlarkDepsetSuccessorGen::Transitive(value.to_value())
        }
    }
}

impl<'v> StarlarkDepsetView<'v> {
    pub fn successor_count(&self) -> usize {
        match self.successors {
            Either::Left(successors) => successors.len(),
            Either::Right(successors) => successors.len(),
        }
    }

    pub fn successor(&self, index: usize) -> Option<StarlarkDepsetSuccessorGen<Value<'v>>> {
        match self.successors {
            Either::Left(successors) => successors.get(index).map(borrow_depset_successor),
            Either::Right(successors) => successors.get(index).map(borrow_depset_successor),
        }
    }

    fn successors(&self) -> impl ExactSizeIterator<Item = StarlarkDepsetSuccessorGen<Value<'v>>> {
        match self.successors {
            Either::Left(successors) => {
                Either::Left(successors.iter().map(borrow_depset_successor))
            }
            Either::Right(successors) => {
                Either::Right(successors.iter().map(borrow_depset_successor))
            }
        }
    }
}

impl<'v> StarlarkDepset<'v> {
    pub fn borrow_from_value(value: Value<'v>) -> Option<StarlarkDepsetView<'v>> {
        fn view<'v, V>(
            value: &'v StarlarkDepsetGen<V>,
            successors: BorrowedDepsetSuccessors<'v>,
        ) -> StarlarkDepsetView<'v> {
            StarlarkDepsetView {
                order: value.order,
                occurrence: &value.occurrence,
                retained: value.retained.as_ref(),
                depth: value.depth,
                element_type: value.element_type.as_ref(),
                successors,
            }
        }
        match Self::from_value(value)? {
            Either::Left(value) => Some(view(value, Either::Left(&value.successors))),
            Either::Right(value) => Some(view(value, Either::Right(&value.successors))),
        }
    }

    /// Check the actual nonempty File row, not a native materialization.
    #[doc(hidden)]
    pub fn has_evaluator_file_successors(value: Value<'v>) -> bool {
        fn check<V>(row: &StarlarkDepsetGen<V>) -> bool {
            row.evaluator_successors
                && row.retained.is_none()
                && row.element_type.as_deref() == Some(AnalysisValueType::Artifact.as_str())
                && !row.successors.is_empty()
        }
        match Self::from_value(value) {
            Some(Either::Left(row)) => check(row),
            Some(Either::Right(row)) => check(row),
            None => false,
        }
    }

    /// Visit actual successor values without copying the successor vector.
    /// Both direct and transitive entries preserve their original Value owner;
    /// the consumer controls its budget and may stop with an error.
    pub fn visit_successors_from_value(
        value: Value<'v>,
        visitor: &mut dyn FnMut(Value<'v>) -> Result<(), String>,
    ) -> Result<bool, String> {
        let Some(value) = Self::borrow_from_value(value) else {
            return Ok(false);
        };
        for successor in value.successors() {
            let child = match successor {
                StarlarkDepsetSuccessorGen::Direct(child)
                | StarlarkDepsetSuccessorGen::Transitive(child) => child,
            };
            visitor(child)?;
        }
        Ok(true)
    }
    /// Borrow element type and successor count before a consumer projects owned
    /// metadata. Retained native DAGs may intentionally expose no successors.
    pub fn visit_metadata_from_value(
        value: Value<'v>,
        visitor: &mut dyn FnMut(Option<&str>, usize, bool) -> Result<(), String>,
    ) -> Result<bool, String> {
        let Some(value) = Self::borrow_from_value(value) else {
            return Ok(false);
        };
        visitor(
            value.element_type.map(CompactString::as_str),
            value.successor_count(),
            value.retained.is_some(),
        )?;
        Ok(true)
    }

    pub fn direct_from_value(value: Value<'v>) -> Option<Vec<Value<'v>>> {
        Self::borrow_from_value(value).map(|value| {
            value
                .successors()
                .filter_map(|successor| match successor {
                    StarlarkDepsetSuccessorGen::Direct(value) => Some(value),
                    StarlarkDepsetSuccessorGen::Transitive(_) => None,
                })
                .collect()
        })
    }

    /// Borrow a retained native DAG without cloning metadata or successors.
    pub fn retained_from_value(value: Value<'v>) -> Option<&'v AnalysisDepset> {
        match Self::from_value(value)? {
            starlark::__macro_refs::Either::Left(value) => value.retained.as_ref(),
            starlark::__macro_refs::Either::Right(value) => value.retained.as_ref(),
        }
    }

    fn occurrence_from_value(value: Value<'v>) -> Option<&'v AnalysisDepsetOccurrence> {
        match Self::from_value(value)? {
            starlark::__macro_refs::Either::Left(value) => Some(&value.occurrence),
            starlark::__macro_refs::Either::Right(value) => Some(&value.occurrence),
        }
    }

    pub fn parts_from_value(
        value: Value<'v>,
    ) -> Option<(
        DepsetOrder,
        Option<CompactString>,
        AnalysisDepsetOccurrence,
        Option<AnalysisDepset>,
        usize,
        Vec<StarlarkDepsetSuccessorGen<Value<'v>>>,
    )> {
        let value = Self::borrow_from_value(value)?;
        Some((
            value.order,
            value.element_type.cloned(),
            value.occurrence.dupe(),
            value.retained.cloned(),
            value.depth,
            value.successors().collect(),
        ))
    }

    /// Borrow the actual typed depset logical depth before copying metadata.
    pub fn depth_from_value(value: Value<'v>) -> Option<usize> {
        match Self::from_value(value)? {
            starlark::__macro_refs::Either::Left(value) => Some(value.depth),
            starlark::__macro_refs::Either::Right(value) => Some(value.depth),
        }
    }

    fn order_from_value(value: Value<'v>) -> Option<DepsetOrder> {
        match Self::from_value(value)? {
            starlark::__macro_refs::Either::Left(value) => Some(value.order),
            starlark::__macro_refs::Either::Right(value) => Some(value.order),
        }
    }

    fn singleton_from_value(value: Value<'v>) -> Option<Value<'v>> {
        fn singleton<'v, V: ValueLike<'v>>(value: &StarlarkDepsetGen<V>) -> Option<Value<'v>> {
            match value.successors.as_slice() {
                [StarlarkDepsetSuccessorGen::Direct(value)] => Some(value.to_value()),
                _ => None,
            }
        }
        match Self::from_value(value)? {
            starlark::__macro_refs::Either::Left(value) => singleton(value),
            starlark::__macro_refs::Either::Right(value) => singleton(value),
        }
    }

    fn visit_successors_reverse<E>(
        value: Value<'v>,
        visitor: &mut impl FnMut(DepsetSuccessor<Value<'v>, EvaluatorDepset<'v>>) -> Result<(), E>,
    ) -> Option<Result<(), E>> {
        fn visit<'v, V: ValueLike<'v>, E>(
            value: &StarlarkDepsetGen<V>,
            visitor: &mut impl FnMut(DepsetSuccessor<Value<'v>, EvaluatorDepset<'v>>) -> Result<(), E>,
        ) -> Result<(), E> {
            for successor in value.successors.iter().rev() {
                visitor(match successor {
                    StarlarkDepsetSuccessorGen::Direct(value) => {
                        DepsetSuccessor::Direct(value.to_value())
                    }
                    StarlarkDepsetSuccessorGen::Transitive(value) => {
                        DepsetSuccessor::Transitive(EvaluatorDepset(value.to_value()))
                    }
                })?;
            }
            Ok(())
        }
        match Self::from_value(value)? {
            starlark::__macro_refs::Either::Left(value) => Some(visit(value, visitor)),
            starlark::__macro_refs::Either::Right(value) => Some(visit(value, visitor)),
        }
    }
    pub(crate) fn flatten(value: Value<'v>) -> starlark::Result<Vec<Value<'v>>> {
        traverse_depset(
            &EvaluatorDepset(value),
            |value| {
                value
                    .get_hashed()
                    .map(|value| u64::from(value.hash().get()))
            },
            |left, right| left.equals(*right),
        )
    }
}

#[derive(Clone, Copy)]
struct EvaluatorDepset<'v>(Value<'v>);

impl<'v> DepsetView for EvaluatorDepset<'v> {
    type Item = Value<'v>;
    type NodeKey = ValueIdentity<'v>;
    fn order(&self) -> DepsetOrder {
        StarlarkDepset::order_from_value(self.0).expect("evaluator depset view wraps a depset")
    }
    fn depth(&self) -> usize {
        StarlarkDepset::depth_from_value(self.0).expect("evaluator depset view wraps a depset")
    }
    fn node_key(&self) -> Self::NodeKey {
        self.0.identity()
    }
    fn singleton_item(&self) -> Option<Self::Item> {
        StarlarkDepset::singleton_from_value(self.0)
    }

    fn for_each_successor_reverse<E>(
        &self,
        mut visitor: impl FnMut(DepsetSuccessor<Self::Item, Self>) -> Result<(), E>,
    ) -> Result<(), E> {
        StarlarkDepset::visit_successors_reverse(self.0, &mut visitor)
            .expect("evaluator depset view wraps a depset")
    }
}

pub fn alloc_starlark_depset(
    heap: &starlark::values::FrozenHeap,
    retained: AnalysisDepset,
    successors: Vec<StarlarkDepsetSuccessorGen<FrozenValue>>,
) -> FrozenValue {
    alloc_starlark_depset_parts(
        heap,
        retained.order(),
        (retained.element_type() != AnalysisValueType::Empty)
            .then(|| CompactString::new(retained.element_type().as_str())),
        retained.occurrence(),
        Some(retained.clone()),
        retained.depth(),
        successors,
    )
}

/// Allocate a trusted native depset view without validating or rebuilding its DAG.
/// `element_type` must be None exactly when the represented set is empty,
/// including retained views whose successors are intentionally not materialized.
/// Native producers preserve this fact independently of caller-supplied depth.
pub fn alloc_starlark_depset_parts(
    heap: &starlark::values::FrozenHeap,
    order: DepsetOrder,
    element_type: Option<CompactString>,
    occurrence: AnalysisDepsetOccurrence,
    retained: Option<AnalysisDepset>,
    depth: usize,
    successors: Vec<StarlarkDepsetSuccessorGen<FrozenValue>>,
) -> FrozenValue {
    heap.alloc(StarlarkDepsetGen {
        order,
        evaluator_successors: false,
        element_type,
        occurrence,
        retained,
        depth,
        successors,
    })
}

/// Consume the caller-admitted successor vector and admit the frozen wrapper.
pub fn alloc_budgeted_starlark_depset(
    heap: &FrozenHeap,
    budget: &ExecutionBudget,
    retained: AnalysisDepset,
    successors: Vec<StarlarkDepsetSuccessorGen<FrozenValue>>,
) -> Result<FrozenValue, ExecutionLimit> {
    let element_type = retained.element_type();
    let depth = retained.depth();
    alloc_budgeted_starlark_depset_parts(
        heap,
        budget,
        retained.order(),
        (element_type != AnalysisValueType::Empty).then(|| element_type.as_str()),
        retained.occurrence(),
        Some(retained),
        depth,
        successors,
    )
}

/// Consume already-admitted, ordered successors. The only new allocation is
/// the frozen wrapper. The element-type spelling has static backing.
#[allow(clippy::too_many_arguments)]
pub fn alloc_budgeted_starlark_depset_parts(
    heap: &FrozenHeap,
    budget: &ExecutionBudget,
    order: DepsetOrder,
    element_type: Option<&'static str>,
    occurrence: AnalysisDepsetOccurrence,
    retained: Option<AnalysisDepset>,
    depth: usize,
    successors: Vec<StarlarkDepsetSuccessorGen<FrozenValue>>,
) -> Result<FrozenValue, ExecutionLimit> {
    heap.alloc_budgeted_simple(budget, || StarlarkDepsetGen {
        order,
        evaluator_successors: false,
        element_type: element_type.map(CompactString::const_new),
        occurrence,
        retained,
        depth,
        successors,
    })
}

impl<V> fmt::Display for StarlarkDepsetGen<V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("depset(...)")
    }
}

#[starlark_value(type = "depset")]
impl<'v, V: starlark::values::ValueLike<'v>> StarlarkValue<'v> for StarlarkDepsetGen<V>
where
    Self: ProvidesStaticType<'v>,
{
    type Canonical = FrozenStarlarkDepset;

    fn to_bool(&self) -> bool {
        self.element_type.is_some()
    }

    fn equals(&self, other: Value<'v>) -> starlark::Result<bool> {
        Ok(StarlarkDepset::occurrence_from_value(other)
            .is_some_and(|occurrence| self.occurrence == *occurrence))
    }

    fn write_hash(&self, hasher: &mut StarlarkHasher) -> starlark::Result<()> {
        self.occurrence.hash(hasher);
        Ok(())
    }

    fn provide(&'v self, demand: &mut Demand<'_, 'v>) {
        demand.provide_value::<&dyn StarlarkStructuralValue>(self);
    }

    fn get_methods() -> Option<&'static Methods> {
        DEPSET_METHODS.methods(starlark_depset_methods)
    }

    fn get_methods_bounded() -> Option<&'static Methods> {
        DEPSET_METHODS.get()
    }
}

impl<'v, V: ValueLike<'v>> StarlarkStructuralValue for StarlarkDepsetGen<V> {
    fn is_structurally_immutable(&self) -> bool {
        true
    }

    fn write_structural_hash(&self, hasher: &mut StarlarkHasher) -> starlark::Result<()> {
        self.occurrence.hash(hasher);
        Ok(())
    }
}

static DEPSET_METHODS: MethodsStatic = MethodsStatic::new();

/// Initialize the fixed depset method table before bounded formatter execution.
pub fn prepare_bounded_depset_methods() {
    let _ = DEPSET_METHODS.methods(starlark_depset_methods);
}

#[starlark_module]
fn starlark_depset_methods(builder: &mut MethodsBuilder) {
    #[starlark(bounded_method)]
    fn to_list<'v>(
        this: Value<'v>,
        eval: &mut Evaluator<'v, '_, '_>,
    ) -> starlark::Result<Value<'v>> {
        let heap = eval.heap();
        if let Some(budget) = heap.execution_budget() {
            let values = depset_budget::flatten(this, budget)?;
            return Ok(heap.alloc_budgeted_list(values.into_iter())?);
        }
        Ok(heap.alloc(StarlarkDepset::flatten(this)?))
    }
}

#[derive(Debug, Trace, Freeze, ProvidesStaticType, NoSerialize, Allocative)]
pub struct StarlarkDefaultInfoGen<V> {
    files: Option<V>,
    runfiles: Option<V>,
    data_runfiles: Option<V>,
    default_runfiles: Option<V>,
    executable: Option<V>,
}

pub type StarlarkDefaultInfo<'v> = StarlarkDefaultInfoGen<Value<'v>>;
type FrozenStarlarkDefaultInfo = StarlarkDefaultInfoGen<FrozenValue>;
starlark::starlark_complex_values!(StarlarkDefaultInfo);

impl<'v> StarlarkDefaultInfo<'v> {
    pub fn fields_from_value(value: Value<'v>) -> Option<StarlarkDefaultInfoFields<'v>> {
        fn fields<'v, V: ValueLike<'v>>(
            value: &StarlarkDefaultInfoGen<V>,
        ) -> StarlarkDefaultInfoFields<'v> {
            StarlarkDefaultInfoFields {
                files: value.files.map(|value| value.to_value()),
                runfiles: value.runfiles.map(|value| value.to_value()),
                data_runfiles: value.data_runfiles.map(|value| value.to_value()),
                default_runfiles: value.default_runfiles.map(|value| value.to_value()),
                executable: value.executable.map(|value| value.to_value()),
            }
        }
        match Self::from_value(value)? {
            starlark::__macro_refs::Either::Left(value) => Some(fields(value)),
            starlark::__macro_refs::Either::Right(value) => Some(fields(value)),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct StarlarkDefaultInfoFields<'v> {
    pub files: Option<Value<'v>>,
    pub runfiles: Option<Value<'v>>,
    pub data_runfiles: Option<Value<'v>>,
    pub default_runfiles: Option<Value<'v>>,
    pub executable: Option<Value<'v>>,
}

impl<V> fmt::Display for StarlarkDefaultInfoGen<V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DefaultInfo(...)")
    }
}

#[starlark_value(type = "DefaultInfo")]
impl<'v, V: starlark::values::ValueLike<'v>> StarlarkValue<'v> for StarlarkDefaultInfoGen<V>
where
    Self: ProvidesStaticType<'v>,
{
    type Canonical = FrozenStarlarkDefaultInfo;
}

#[derive(Debug, ProvidesStaticType, NoSerialize, Allocative)]
pub(crate) struct AnalysisBuiltinCallable {
    name: &'static str,
}

/// Complete immutable instance state of Loading's fixed analysis builtin class.
/// This certifies the actual Rust class and API variant for retained identity;
/// execution must still invoke the original value with its ordinary phase checks.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum AnalysisBuiltinCallableApi {
    Depset,
    DefaultInfo,
    ToolchainInfo,
}

/// Borrow a certificate only from the actual fixed builtin callable class.
/// It has no stored receiver, ParametersSpec, defaults, annotations, or captures.
/// Its manual argument binding is part of the fixed Rust implementation, rather
/// than an empty callable signature. Unknown instance states are not admitted.
pub fn analysis_builtin_callable_api(value: Value<'_>) -> Option<AnalysisBuiltinCallableApi> {
    let actual = value.downcast_ref::<AnalysisBuiltinCallable>()?;
    match actual.name {
        "depset" => Some(AnalysisBuiltinCallableApi::Depset),
        "DefaultInfo" => Some(AnalysisBuiltinCallableApi::DefaultInfo),
        "ToolchainInfo" => Some(AnalysisBuiltinCallableApi::ToolchainInfo),
        _ => None,
    }
}

/// Allocate the original fixed builtin callable with an admitted typed state.
/// This does not replace its invoke implementation or relax phase restrictions.
pub fn alloc_frozen_analysis_builtin_callable(
    heap: &starlark::values::FrozenHeap,
    api: AnalysisBuiltinCallableApi,
) -> FrozenValue {
    let name = match api {
        AnalysisBuiltinCallableApi::Depset => "depset",
        AnalysisBuiltinCallableApi::DefaultInfo => "DefaultInfo",
        AnalysisBuiltinCallableApi::ToolchainInfo => "ToolchainInfo",
    };
    heap.alloc(AnalysisBuiltinCallable::new(name))
}

/// Analysis-only capability supplied by the existing root analysis evaluator.
/// Loading evaluators intentionally do not install it, so the same frozen
/// callable remains unavailable while a `.bzl` file is evaluated.
#[derive(Debug, ProvidesStaticType)]
pub struct ToolchainInfoAnalysisContext;

#[derive(Debug, Trace, Freeze, ProvidesStaticType, NoSerialize, Allocative)]
pub struct StarlarkToolchainInfoGen<V> {
    #[trace(unsafe_ignore)]
    #[freeze(identity)]
    names: Arc<[CompactString]>,
    values: Vec<V>,
}

pub type StarlarkToolchainInfo<'v> = StarlarkToolchainInfoGen<Value<'v>>;
type FrozenStarlarkToolchainInfo = StarlarkToolchainInfoGen<FrozenValue>;
starlark::starlark_complex_values!(StarlarkToolchainInfo);

impl<'v> StarlarkToolchainInfo<'v> {
    pub fn fields_from_value(value: Value<'v>) -> Option<Vec<(CompactString, Value<'v>)>> {
        fn collect<'v, V: ValueLike<'v>>(
            value: &StarlarkToolchainInfoGen<V>,
        ) -> Vec<(CompactString, Value<'v>)> {
            value
                .names
                .iter()
                .cloned()
                .zip(value.values.iter().map(|value| value.to_value()))
                .collect()
        }
        match Self::from_value(value)? {
            starlark::__macro_refs::Either::Left(value) => Some(collect(value)),
            starlark::__macro_refs::Either::Right(value) => Some(collect(value)),
        }
    }

    pub fn alloc_value(
        heap: Heap<'v>,
        fields: impl IntoIterator<Item = (CompactString, Value<'v>)>,
    ) -> Value<'v> {
        let mut fields = fields.into_iter().collect::<SmallMap<_, _>>();
        fields.sort_keys();
        let (names, values): (Vec<_>, Vec<_>) = fields.into_iter().unzip();
        heap.alloc_complex(StarlarkToolchainInfo {
            names: names.into(),
            values,
        })
    }

    pub fn alloc<'a>(
        heap: &'a starlark::values::FrozenHeap,
        fields: impl IntoIterator<Item = (CompactString, FrozenValue)>,
    ) -> FrozenValue {
        let mut fields = fields.into_iter().collect::<SmallMap<_, _>>();
        fields.sort_keys();
        let (names, values): (Vec<_>, Vec<_>) = fields.into_iter().unzip();
        heap.alloc(StarlarkToolchainInfoGen {
            names: names.into(),
            values,
        })
    }

    /// Materialize an original-free ToolchainInfo in its canonical field order.
    /// The caller admits the child projections and any foreign frozen owners.
    pub fn alloc_budgeted<E: From<ExecutionLimit>>(
        heap: &FrozenHeap,
        budget: &ExecutionBudget,
        occurrence: &ProviderOccurrence,
        materialize: impl FnMut(&AnalysisValue) -> Result<FrozenValue, E>,
    ) -> Result<FrozenValue, E> {
        budget.charge(1, 0)?;
        if !occurrence.identity().is_builtin("ToolchainInfo")
            || occurrence.original_origin().is_some()
        {
            return Err(budget
                .refuse(ExecutionLimit::UnsupportedOperation {
                    operation: "ToolchainInfo materialization",
                    value_type: occurrence.value_type().as_str(),
                })
                .into());
        }
        let (names, values) =
            budgeted_native_fields(budget, occurrence.fields().iter(), materialize)?;
        Ok(
            heap.alloc_budgeted_simple(budget, || StarlarkToolchainInfoGen {
                names: names.into(),
                values,
            })?,
        )
    }
}

impl<V> fmt::Display for StarlarkToolchainInfoGen<V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ToolchainInfo(...)")
    }
}

#[starlark_value(type = "ToolchainInfo")]
impl<'v, V: ValueLike<'v>> StarlarkValue<'v> for StarlarkToolchainInfoGen<V>
where
    Self: ProvidesStaticType<'v>,
{
    type Canonical = FrozenStarlarkToolchainInfo;

    fn equals(&self, other: Value<'v>) -> starlark::Result<bool> {
        let Some(other) = StarlarkToolchainInfo::fields_from_value(other) else {
            return Ok(false);
        };
        if self.names.len() != other.len() {
            return Ok(false);
        }
        for ((name, value), (other_name, other_value)) in self
            .names
            .iter()
            .zip(&self.values)
            .map(|(name, value)| (name, value.to_value()))
            .zip(&other)
        {
            if name != other_name || !value.equals(*other_value)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn write_hash(&self, _hasher: &mut StarlarkHasher) -> starlark::Result<()> {
        Err(starlark::Error::new_other(anyhow::anyhow!(
            "unhashable type: ToolchainInfo"
        )))
    }

    fn provide(&'v self, demand: &mut Demand<'_, 'v>) {
        demand.provide_value::<&dyn StarlarkStructuralValue>(self);
    }

    fn get_attr(&self, attribute: &str, _heap: Heap<'v>) -> Option<Value<'v>> {
        let index = self.names.iter().position(|name| name == attribute)?;
        Some(self.values[index].to_value())
    }

    fn dir_attr(&self) -> Vec<String> {
        self.names.iter().map(ToString::to_string).collect()
    }
}

impl<'v, V: ValueLike<'v>> StarlarkStructuralValue for StarlarkToolchainInfoGen<V> {
    fn is_structurally_immutable(&self) -> bool {
        false
    }

    fn write_structural_hash(&self, hasher: &mut StarlarkHasher) -> starlark::Result<()> {
        "ToolchainInfo".hash(hasher);
        for (name, value) in self.names.iter().zip(&self.values) {
            name.hash(hasher);
            write_starlark_structural_hash(value.to_value(), hasher)?;
        }
        Ok(())
    }
}

impl AnalysisBuiltinCallable {
    pub(crate) const fn new(name: &'static str) -> Self {
        Self { name }
    }
}

fn merge_evaluator_depset_type(
    element_type: &RefCell<Option<CompactString>>,
    candidate: Option<CompactString>,
) -> starlark::Result<()> {
    let Some(candidate) = candidate else {
        return Ok(());
    };
    let mut element_type = element_type.borrow_mut();
    if let Some(existing) = element_type.as_ref() {
        if existing != &candidate {
            return Err(starlark::Error::new_other(anyhow::anyhow!(
                "depset elements have incompatible types `{existing}` and `{candidate}`"
            )));
        }
    } else {
        *element_type = Some(candidate);
    }
    Ok(())
}

pub(crate) fn empty_evaluator_depset<'v>(
    order: DepsetOrder,
    eval: &mut Evaluator<'v, '_, '_>,
) -> Value<'v> {
    let index = match order {
        DepsetOrder::Default => 0,
        DepsetOrder::Postorder => 1,
        DepsetOrder::Preorder => 2,
        DepsetOrder::Topological => 3,
    };
    if let Some(cache) =
        crate::evaluator_roots::empty_depsets(eval.module()).and_then(TupleRef::from_value)
    {
        return cache.content()[index];
    }
    let values = [
        DepsetOrder::Default,
        DepsetOrder::Postorder,
        DepsetOrder::Preorder,
        DepsetOrder::Topological,
    ]
    .map(|order| {
        let retained = AnalysisDepset::empty(order);
        eval.heap().alloc_complex(StarlarkDepset {
            order,
            evaluator_successors: false,
            element_type: None,
            occurrence: retained.occurrence(),
            retained: Some(retained),
            depth: 0,
            successors: Vec::new(),
        })
    });
    let value = values[index];
    crate::evaluator_roots::set_empty_depsets(eval.module(), eval.heap().alloc(AllocTuple(values)));
    value
}

pub fn starlark_provider_identity(value: Value<'_>) -> Option<ProviderIdentity> {
    if let Some(key) = BuiltinProviderKey::from_value(value) {
        return Some(ProviderIdentity::builtin(key.name));
    }
    if let Some(callable) = FrozenUserProviderCallable::from_value(value) {
        return Some(ProviderIdentity::user(callable.id().dupe()));
    }
    if let Some(callable) = value.downcast_ref::<InitializedUserProviderCallable>() {
        return callable
            .id
            .get()
            .map(|id| ProviderIdentity::user(id.dupe()));
    }
    if let Some(callable) = FrozenInitializedUserProviderCallable::from_value(value) {
        return Some(ProviderIdentity::user(callable.id.dupe()));
    }
    if TemplateVariableInfoConstructor::from_value(value).is_some() {
        return Some(ProviderIdentity::builtin("TemplateVariableInfo"));
    }
    if FeatureFlagInfoConstructor::from_value(value).is_some() {
        return Some(ProviderIdentity::builtin("FeatureFlagInfo"));
    }
    if let Some(callable) = AnalysisBuiltinCallable::from_value(value) {
        return matches!(callable.name, "DefaultInfo" | "ToolchainInfo")
            .then(|| ProviderIdentity::builtin(callable.name));
    }
    if OutputGroupInfo::from_value(value).is_some() {
        return Some(ProviderIdentity::builtin("OutputGroupInfo"));
    }
    if RunEnvironmentInfo::from_value(value).is_some() {
        return Some(ProviderIdentity::builtin("RunEnvironmentInfo"));
    }
    if let Some(name) = crate::testing_bootstrap::testing_provider_identity(value) {
        return Some(ProviderIdentity::builtin(name));
    }
    None
}

pub fn configured_target_provider_identity(
    value: Value<'_>,
) -> starlark::Result<Option<ProviderIdentity>> {
    Ok(starlark_provider_identity(value))
}

/// Allocates the existing loading-owned callable token for an admitted
/// analysis provider without installing another evaluator global.
pub fn alloc_starlark_provider_callable(
    heap: &starlark::values::FrozenHeap,
    name: &'static str,
) -> Option<FrozenValue> {
    Some(match name {
        "FeatureFlagInfo" => heap.alloc(FeatureFlagInfoConstructor),
        "TemplateVariableInfo" => heap.alloc(TemplateVariableInfoConstructor),
        "PackageSpecificationInfo" | "ConstraintValueInfo" => {
            heap.alloc(BuiltinProviderKey::new(name))
        }
        "DefaultInfo" | "ToolchainInfo" => heap.alloc(AnalysisBuiltinCallable::new(name)),
        "OutputGroupInfo" => heap.alloc(OutputGroupInfo),
        "RunEnvironmentInfo" => heap.alloc(RunEnvironmentInfo),
        "ExecutionInfo"
        | "InstrumentedFilesInfo"
        | "AnalysisFailureInfo"
        | "AnalysisTestResultInfo" => {
            return crate::testing_bootstrap::alloc_testing_provider_token(heap, name);
        }
        _ => return None,
    })
}

impl fmt::Display for AnalysisBuiltinCallable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name)
    }
}

starlark::starlark_simple_value!(AnalysisBuiltinCallable);

#[starlark_value(type = "analysis_builtin")]
impl<'v> StarlarkValue<'v> for AnalysisBuiltinCallable {
    fn invoke(
        &self,
        _me: Value<'v>,
        args: &Arguments<'v, '_>,
        eval: &mut Evaluator<'v, '_, '_>,
    ) -> starlark::Result<Value<'v>> {
        match self.name {
            "depset" => {
                let positions = args.positions(eval.heap())?.collect::<Vec<_>>();
                if positions.len() > 2 {
                    return Err(starlark::Error::new_other(anyhow::anyhow!(
                        "depset accepts at most two positional arguments"
                    )));
                }
                let names = args.names_map()?;
                if names
                    .keys()
                    .any(|name| !matches!(name.as_str(), "direct" | "order" | "transitive"))
                {
                    return Err(starlark::Error::new_other(anyhow::anyhow!(
                        "depset only supports `direct`, `order`, and `transitive`"
                    )));
                }
                if !positions.is_empty() && names.contains_key("direct") {
                    return Err(starlark::Error::new_other(anyhow::anyhow!(
                        "depset direct specified twice"
                    )));
                }
                if positions.len() == 2 && names.contains_key("order") {
                    return Err(starlark::Error::new_other(anyhow::anyhow!(
                        "depset order specified twice"
                    )));
                }
                let list_values = |name: &str, value: Option<Value<'v>>| {
                    let Some(value) = value.filter(|value| !value.is_none()) else {
                        return Ok(Vec::new());
                    };
                    if let Some(list) = ListRef::from_value(value) {
                        return Ok(list.iter().collect());
                    }
                    if let Some(tuple) = TupleRef::from_value(value) {
                        return Ok(tuple.iter().collect());
                    }
                    Err(starlark::Error::new_other(anyhow::anyhow!(
                        "depset {name} elements must be a sequence"
                    )))
                };
                let direct = list_values(
                    "direct",
                    positions
                        .first()
                        .copied()
                        .or_else(|| names.get("direct").copied()),
                )?;
                let transitive = list_values("transitive", names.get("transitive").copied())?;
                if transitive
                    .iter()
                    .any(|value| StarlarkDepset::from_value(*value).is_none())
                {
                    return Err(starlark::Error::new_other(anyhow::anyhow!(
                        "depset transitive elements must be depsets"
                    )));
                }
                let order = positions
                    .get(1)
                    .copied()
                    .or_else(|| names.get("order").copied())
                    .filter(|value| !value.is_none())
                    .map(|value| {
                        value
                            .unpack_str()
                            .ok_or_else(|| {
                                starlark::Error::new_other(anyhow::anyhow!(
                                    "depset order must be a string"
                                ))
                            })?
                            .parse::<DepsetOrder>()
                            .map_err(|error| starlark::Error::new_other(anyhow::anyhow!(error)))
                    })
                    .transpose()?
                    .unwrap_or(DepsetOrder::Default);

                let element_type = RefCell::new(None);
                let built = build_depset(
                    order,
                    direct,
                    transitive.into_iter().map(EvaluatorDepset).collect(),
                    |value| value.get_hashed().map(|value| u64::from(value.hash().get())),
                    |left, right| left.equals(*right),
                    |value| {
                        if ListRef::from_value(*value).is_some()
                            || DictRef::from_value(*value).is_some()
                            || !starlark_structural_is_immutable(*value)
                        {
                            return Err(starlark::Error::new_other(anyhow::anyhow!(
                                "depset elements must be immutable and may not be lists or dictionaries"
                            )));
                        }
                        merge_evaluator_depset_type(
                            &element_type,
                            Some(CompactString::new(value.get_type())),
                        )
                    },
                    |child| {
                        let (_, child_type, ..) = StarlarkDepset::parts_from_value(child.0)
                            .expect("transitive values were checked as depsets");
                        merge_evaluator_depset_type(&element_type, child_type)
                    },
                )
                .map_err(|error| match error {
                    DepsetBuildError::Element(error) => error,
                    DepsetBuildError::Depset(error) => {
                        starlark::Error::new_other(anyhow::anyhow!(error))
                    }
                })?;
                let (depth, successors) = match built {
                    DepsetBuild::Empty => return Ok(empty_evaluator_depset(order, eval)),
                    DepsetBuild::Reuse(value) => return Ok(value.0),
                    DepsetBuild::Dereference(child) => (
                        child.depth(),
                        vec![StarlarkDepsetSuccessorGen::Transitive(child.0)],
                    ),
                    DepsetBuild::Node(successors, depth) => {
                        let successors = successors
                            .into_iter()
                            .map(|successor| match successor {
                                DepsetSuccessor::Direct(value) => {
                                    StarlarkDepsetSuccessorGen::Direct(value)
                                }
                                DepsetSuccessor::Transitive(value) => {
                                    StarlarkDepsetSuccessorGen::Transitive(value.0)
                                }
                            })
                            .collect();
                        (depth, successors)
                    }
                };
                Ok(eval.heap().alloc_complex(StarlarkDepset {
                    order,
                    evaluator_successors: true,
                    element_type: element_type.into_inner(),
                    occurrence: AnalysisDepsetOccurrence::new(),
                    retained: None,
                    depth,
                    successors,
                }))
            }
            "DefaultInfo" => {
                args.no_positional_args(eval.heap())?;
                let names = args.names_map()?;
                if names.len() > 5
                    || names.keys().any(|name| {
                        !matches!(
                            name.as_str(),
                            "files"
                                | "runfiles"
                                | "data_runfiles"
                                | "default_runfiles"
                                | "executable"
                        )
                    })
                {
                    return Err(starlark::Error::new_other(anyhow::anyhow!(
                        "DefaultInfo only supports optional named arguments `files`, `runfiles`, `data_runfiles`, `default_runfiles`, and `executable`"
                    )));
                }
                let optional = |name| names.get(name).copied().filter(|value| !value.is_none());
                Ok(eval.heap().alloc(StarlarkDefaultInfo {
                    files: optional("files"),
                    runfiles: optional("runfiles"),
                    data_runfiles: optional("data_runfiles"),
                    default_runfiles: optional("default_runfiles"),
                    executable: optional("executable"),
                }))
            }
            "ToolchainInfo" => {
                if eval.extra.is_none_or(|extra| {
                    extra
                        .downcast_ref::<ToolchainInfoAnalysisContext>()
                        .is_none()
                        && extra
                            .downcast_ref::<crate::subrule_invocation::AnalysisEvaluationContext>()
                            .is_none()
                }) {
                    return Err(starlark::Error::new_other(anyhow::anyhow!(
                        "unsupported analysis builtin ToolchainInfo"
                    )));
                }
                args.no_positional_args(eval.heap())?;
                let names = args.names_map()?;
                let mut fields = names
                    .iter()
                    .map(|(name, value)| (CompactString::new(name.as_str()), *value))
                    .collect::<SmallMap<_, _>>();
                fields.sort_keys();
                let (names, values): (Vec<_>, Vec<_>) = fields.into_iter().unzip();
                Ok(eval.heap().alloc_complex(StarlarkToolchainInfo {
                    names: names.into(),
                    values,
                }))
            }
            _ => Err(starlark::Error::new_other(anyhow::anyhow!(
                "unsupported analysis builtin {}",
                self.name
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use slug_build_api_v2::ProviderId;
    use slug_build_api_v2::ProviderIdentity;
    use starlark::environment::Module;
    use starlark::eval::Evaluator;
    use starlark::syntax::AstModule;
    use starlark::syntax::Dialect;
    use starlark::values::Value;

    use super::AnalysisBuiltinCallable;
    use super::BuiltinProviderKey;
    use super::FeatureFlagInfoConstructor;
    use super::StarlarkDefaultInfo;
    use super::TemplateVariableInfoConstructor;
    use super::alloc_starlark_provider_callable;
    use super::configured_target_provider_identity;
    use super::starlark_provider_identity;
    use crate::package::loading_globals;

    fn evaluate(source: &str) -> Result<[bool; 5], String> {
        let ast = AstModule::parse("provider_test.bzl", source.to_owned(), &Dialect::Standard)
            .map_err(|error| error.to_string())?;
        let module = Module::new();
        Evaluator::new(&module)
            .eval_module(ast, &loading_globals())
            .map_err(|error| error.to_string())?;
        let value = module
            .get("result")
            .ok_or_else(|| "result was not defined".to_owned())?;
        let fields = StarlarkDefaultInfo::fields_from_value(value)
            .ok_or_else(|| "not DefaultInfo".to_owned())?;
        Ok([
            fields.files.is_some(),
            fields.runfiles.is_some(),
            fields.data_runfiles.is_some(),
            fields.default_runfiles.is_some(),
            fields.executable.is_some(),
        ])
    }

    fn evaluate_module(source: &str) -> Result<starlark::environment::FrozenModule, String> {
        let ast = AstModule::parse("depset_test.bzl", source.to_owned(), &Dialect::Standard)
            .map_err(|error| error.to_string())?;
        let module = Module::new();
        Evaluator::new(&module)
            .eval_module(ast, &loading_globals())
            .map_err(|error| error.to_string())?;
        module.freeze().map_err(|error| format!("{error:?}"))
    }

    #[test]
    fn template_variable_info_key_identity_and_restoration_are_configured() {
        let heap = starlark::values::FrozenHeap::new();
        let template = heap.alloc(TemplateVariableInfoConstructor);
        let identity = starlark_provider_identity(template.to_value()).unwrap();
        assert!(identity.is_builtin("TemplateVariableInfo"));
        assert_eq!(
            configured_target_provider_identity(template.to_value()).unwrap(),
            Some(identity)
        );
        let restored = alloc_starlark_provider_callable(&heap, "TemplateVariableInfo").unwrap();
        assert!(template.to_value().equals(restored.to_value()).unwrap());
        assert_eq!(
            template.to_value().get_hashed().unwrap().hash(),
            restored.to_value().get_hashed().unwrap().hash()
        );
        for name in ["DefaultInfo", "ToolchainInfo"] {
            let value = heap.alloc(AnalysisBuiltinCallable::new(name));
            assert_eq!(
                starlark_provider_identity(value.to_value()).unwrap().name(),
                name
            );
        }
        evaluate_module("X=platform_common.TemplateVariableInfo({})").unwrap();
    }

    #[test]
    fn config_feature_flag_info_has_callable_singleton_builtin_identity() {
        let module = evaluate_module(
            "KEY = config_common.FeatureFlagInfo\n\
             AGAIN = config_common.FeatureFlagInfo\n\
             KEY_TYPE = type(KEY)\n\
             KEY_REPR = repr(KEY)\n\
             HAS_KEY = 'FeatureFlagInfo' in dir(config_common)\n\
             HAS_TOOLCHAIN = 'toolchain_type' in dir(config_common)\n",
        )
        .unwrap();
        let key_owned = module.get("KEY").unwrap();
        let again_owned = module.get("AGAIN").unwrap();
        let key = key_owned.value();
        let again = again_owned.value();
        assert_eq!(
            module.get("KEY_TYPE").unwrap().unpack_str(),
            Some("Provider")
        );
        assert_eq!(
            module.get("KEY_REPR").unwrap().unpack_str(),
            Some("<function FeatureFlagInfo>")
        );
        assert_eq!(module.get("HAS_KEY").unwrap().unpack_bool(), Some(true));
        assert_eq!(
            module.get("HAS_TOOLCHAIN").unwrap().unpack_bool(),
            Some(true)
        );
        assert!(key.equals(again).unwrap());
        let hash = |value: Value<'_>| value.get_hashed().unwrap().hash();
        assert_eq!(hash(key), hash(again));
        let heap = starlark::values::FrozenHeap::new();
        let rematerialized = heap.alloc(FeatureFlagInfoConstructor);
        assert!(key.equals(rematerialized.to_value()).unwrap());
        assert_eq!(hash(key), hash(rematerialized.to_value()));
        assert_eq!(
            starlark_provider_identity(key),
            Some(ProviderIdentity::builtin("FeatureFlagInfo"))
        );
        assert_ne!(
            starlark_provider_identity(key),
            Some(ProviderIdentity::user(
                ProviderId::unqualified("FeatureFlagInfo").unwrap()
            ))
        );
        let ordinary = heap.alloc(BuiltinProviderKey::new("PackageSpecificationInfo"));
        assert!(!key.equals(ordinary.to_value()).unwrap());
        assert_ne!(hash(key), hash(ordinary.to_value()));
        assert_eq!(
            configured_target_provider_identity(key).unwrap(),
            Some(ProviderIdentity::builtin("FeatureFlagInfo"))
        );
        assert_eq!(
            configured_target_provider_identity(ordinary.to_value()).unwrap(),
            Some(ProviderIdentity::builtin("PackageSpecificationInfo"))
        );
        let callable = evaluate_module("X=config_common.FeatureFlagInfo(value='enabled')").unwrap();
        assert_eq!(
            callable.get("X").unwrap().value().get_type(),
            "FeatureFlagInfo"
        );
    }

    #[test]
    fn config_feature_flag_info_constructor_and_instance_identity() {
        let module = evaluate_module(
            "FIRST = config_common.FeatureFlagInfo('ready')\n\
             ALIAS = FIRST\n\
             AGAIN = config_common.FeatureFlagInfo(value = 'ready')\n\
             VALUE = FIRST.value\n\
             ERROR = FIRST.error\n\
             VALID = FIRST.is_valid_value('anything')\n\
             INSTANCE_TYPE = type(FIRST)\n\
             INSTANCE_REPR = repr(FIRST)\n",
        )
        .unwrap();
        let first = module.get("FIRST").unwrap();
        let alias = module.get("ALIAS").unwrap();
        let again = module.get("AGAIN").unwrap();
        assert!(first.value().equals(alias.value()).unwrap());
        assert!(!first.value().equals(again.value()).unwrap());
        assert_eq!(
            first.value().get_hashed().unwrap().hash(),
            alias.value().get_hashed().unwrap().hash()
        );
        assert_eq!(module.get("VALUE").unwrap().unpack_str(), Some("ready"));
        assert!(module.get("ERROR").unwrap().value().is_none());
        assert_eq!(module.get("VALID").unwrap().unpack_bool(), Some(true));
        assert_eq!(
            module.get("INSTANCE_TYPE").unwrap().unpack_str(),
            Some("FeatureFlagInfo")
        );
        assert_eq!(
            module.get("INSTANCE_REPR").unwrap().unpack_str(),
            Some("struct(error = None, value = \"ready\")")
        );
        let heap = starlark::values::FrozenHeap::new();
        let restored = super::alloc_frozen_feature_flag_info(
            &heap,
            super::feature_flag_info(first.value()).unwrap(),
        );
        assert!(first.value().equals(restored.to_value()).unwrap());
    }

    #[test]
    fn config_feature_flag_info_rejects_invalid_constructor_arguments() {
        for (arguments, expected) in [
            ("", "missing required value"),
            ("None", "must be a string"),
            ("1", "must be a string"),
            ("'a', 'b'", "one value string"),
            ("'a', value = 'b'", "specified twice"),
            ("other = 'a'", "one value string"),
        ] {
            let error = evaluate_module(&format!("X = config_common.FeatureFlagInfo({arguments})"))
                .unwrap_err();
            assert!(error.contains(expected), "{arguments}: {error}");
        }
        let error = evaluate_module("X = config_common.FeatureFlagInfo('ok').is_valid_value(1)")
            .unwrap_err();
        assert!(
            error.contains("Type of parameter `value` doesn't match, expected `str`, actual `int"),
            "{error}"
        );
        let error = evaluate_module("X = PackageSpecificationInfo()").unwrap_err();
        assert!(error.contains("not supported"), "{error}");
    }

    #[test]
    fn default_info_omitted_and_none_arguments_are_equivalent() {
        assert_eq!(evaluate("result = DefaultInfo()").unwrap(), [false; 5]);
        assert_eq!(
            evaluate("result = DefaultInfo(files = None, runfiles = None, data_runfiles = None, default_runfiles = None, executable = None)").unwrap(),
            [false; 5]
        );
        assert_eq!(
            evaluate(
                "result = DefaultInfo(files = depset(), runfiles = struct(), executable = 'x')"
            )
            .unwrap(),
            [true, true, false, false, true]
        );
    }

    #[test]
    fn default_info_rejects_non_admitted_arguments() {
        let error = evaluate("result = DefaultInfo(unknown = None)").unwrap_err();
        assert!(
            error.contains("only supports optional named arguments"),
            "{error}"
        );
    }

    #[test]
    fn depset_sequences_positional_order_and_empty_interning_share_one_constructor() {
        let module = evaluate_module("A=depset()\nB=depset(direct=())\nP=depset((), 'postorder')\nQ=depset(direct=[], order='postorder')\nCHILD=depset((1,), 'postorder')\nVALUES=depset((2,), 'postorder', transitive=(CHILD,)).to_list()\n").unwrap();
        let a = module.get("A").unwrap();
        let b = module.get("B").unwrap();
        let p = module.get("P").unwrap();
        let q = module.get("Q").unwrap();
        assert!(a.value().ptr_eq(b.value()));
        assert!(p.value().ptr_eq(q.value()));
        assert!(!a.value().ptr_eq(p.value()));
        assert_eq!(module.get("VALUES").unwrap().value().to_string(), "[1, 2]");

        for source in [
            "X = depset([], 'postorder', order = 'postorder')",
            "X = depset([], 'postorder', [])",
        ] {
            assert!(evaluate_module(source).is_err(), "{source}");
        }
    }
}

#[cfg(test)]
mod depset_truth_tests;

#[cfg(test)]
mod provider_fields_visit_tests;

#[cfg(test)]
mod analysis_builtin_certificate_tests;

#[cfg(test)]
mod bounded_frozen_view_tests;

/// Complete fixed native provider-token class state, obtained by typed inspection.
/// This is a certificate for retaining the original, never replacement execution.
pub fn native_provider_token(value: Value<'_>) -> Option<(&'static str, ProviderIdentity)> {
    let class = if BuiltinProviderKey::from_value(value).is_some() {
        "BuiltinProviderKey"
    } else if TemplateVariableInfoConstructor::from_value(value).is_some() {
        "TemplateVariableInfoConstructor"
    } else if FeatureFlagInfoConstructor::from_value(value).is_some() {
        "FeatureFlagInfoConstructor"
    } else if OutputGroupInfo::from_value(value).is_some() {
        "OutputGroupInfo"
    } else if RunEnvironmentInfo::from_value(value).is_some() {
        "RunEnvironmentInfo"
    } else {
        return None;
    };
    Some((class, starlark_provider_identity(value)?))
}
