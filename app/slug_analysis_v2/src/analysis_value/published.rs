//! Original frozen values owned by a sealed publication. Execution stays in the
//! destination's ordinary evaluator; this binding has no invocation interface.
pub(crate) mod original_roots;
pub(crate) mod project;

use std::any::Any;
use std::fmt;
use std::sync::Arc;
use std::sync::LazyLock;

use compact_str::CompactString;
use slug_build_api_v2::published_value::PublishedOriginalBinding;
use slug_build_api_v2::published_value::PublishedValueArena;
use slug_build_api_v2::published_value::PublishedValueRef;
#[cfg(test)]
use starlark::values::FrozenHeap;
use starlark::values::FrozenValue;
use starlark::values::OwnedFrozenValue;
use starlark::values::ValueLike;
use starlark::values::tuple::TupleRef;

use self::original_roots::RootLayout;

pub(crate) struct StarlarkPublishedOriginals {
    roots: OwnedFrozenValue,
    root_count: usize,
    anchor_count: usize,
    layout: RootLayout,
    imports: Arc<[PublishedValueArena]>,
}

impl fmt::Debug for StarlarkPublishedOriginals {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StarlarkPublishedOriginals")
            .field("root_count", &self.root_count)
            .field("anchor_count", &self.anchor_count)
            .field("imports", &self.imports.len())
            .finish_non_exhaustive()
    }
}

impl StarlarkPublishedOriginals {
    #[cfg(test)]
    pub(crate) fn new(
        roots: OwnedFrozenValue,
        imports: Arc<[PublishedValueArena]>,
    ) -> Result<Self, String> {
        Self::with_layout(roots, RootLayout::default(), imports)
    }

    pub(crate) fn with_layout(
        roots: OwnedFrozenValue,
        layout: RootLayout,
        imports: Arc<[PublishedValueArena]>,
    ) -> Result<Self, String> {
        let tuple = TupleRef::from_value(roots.value())
            .ok_or("publication original roots must be a frozen tuple")?;
        let anchor_count = tuple.len();
        let root_count = layout.root_count(anchor_count);
        if root_count > slug_build_api_v2::callable_graph::CALLABLE_GRAPH_NODE_LIMIT {
            return Err("publication original root count limit".into());
        }
        if tuple.iter().any(|value| value.unpack_frozen().is_none()) {
            return Err("publication original tuple contains a mutable root".into());
        }
        Ok(Self {
            roots,
            root_count,
            anchor_count,
            layout,
            imports,
        })
    }

    pub(crate) fn owned_root(&self, index: usize) -> Result<OwnedFrozenValue, String> {
        if index >= self.root_count {
            return Err("publication original root slot is out of bounds".into());
        }
        let anchor = self
            .layout
            .anchor_index(index)
            .ok_or("publication executable has no anchor")?;
        Ok(self.owned_anchor(anchor))
    }

    fn owned_anchor(&self, anchor: usize) -> OwnedFrozenValue {
        self.roots.map(|tuple| {
            TupleRef::from_value(tuple.to_value())
                .expect("validated frozen tuple")
                .content()[anchor]
                .unpack_frozen()
                .expect("validated frozen root")
        })
    }
}

impl PublishedOriginalBinding for StarlarkPublishedOriginals {
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn root_count(&self) -> usize {
        self.root_count
    }
    fn retained_root_records(&self) -> usize {
        self.layout.retained_records(self.anchor_count)
    }
    fn imported_arenas(&self) -> &[PublishedValueArena] {
        &self.imports
    }
}

#[cfg(test)]
pub(crate) fn materialize_original(
    original: &PublishedValueRef,
    heap: &FrozenHeap,
) -> Result<FrozenValue, String> {
    original_roots::OriginalReplay::default()
        .owned_root(original, |_, _| Ok(()))
        .map_err(original_roots::ReplayError::message)?
        .owned_value(heap)
        .unpack_frozen()
        .ok_or_else(|| "original publication root is not frozen".into())
}

/// Borrow complete physical views before descriptor traversal allocates rows.
pub(crate) fn configured_target_view<'v>(
    value: starlark::values::Value<'v>,
) -> Option<(
    &'v slug_build_api_v2::ConfiguredTargetValue,
    &'v starlark_map::small_map::SmallMap<slug_build_api_v2::ProviderIdentity, FrozenValue>,
)> {
    let value = super::AnalysisConfiguredTargetValue::from_value(value)?;
    Some((&value.retained, &value.providers))
}

pub(crate) fn runfiles_value(
    value: starlark::values::Value<'_>,
) -> Option<(
    &slug_build_api_v2::RetainedRunfiles,
    &slug_build_api_v2::RunfilesOccurrence,
)> {
    let value = super::StarlarkRunfiles::from_value(value)?;
    Some((value.value.retained(), value.value.occurrence()))
}

const FILES_TO_RUN_FIELDS: [&str; 3] = ["executable", "runfiles_manifest", "repo_mapping_manifest"];

pub(crate) fn provider_header(
    value: starlark::values::Value<'_>,
) -> Option<(
    slug_build_api_v2::ProviderIdentity,
    usize,
    Option<&slug_build_api_v2::FilesToRunProvider>,
    Option<&Arc<[CompactString]>>,
)> {
    static INSTRUMENTED_FIELDS: LazyLock<Arc<[CompactString]>> = LazyLock::new(|| {
        Arc::from(super::empty_instrumented_files::FIELDS.map(CompactString::const_new))
    });
    static FILES_TO_RUN_NAMES: LazyLock<Arc<[CompactString]>> = LazyLock::new(|| {
        let mut names = FILES_TO_RUN_FIELDS.map(CompactString::const_new);
        names.sort_unstable();
        Arc::from(names)
    });
    if super::EmptyInstrumentedFiles::from_value(value).is_some() {
        return Some((
            slug_build_api_v2::ProviderIdentity::builtin("InstrumentedFilesInfo"),
            2,
            None,
            Some(&INSTRUMENTED_FIELDS),
        ));
    }
    if let Some(value) = super::BuiltinProviderView::from_value(value) {
        return Some((
            value.identity.clone(),
            value.fields.iter().len(),
            None,
            value.fields.published_names(),
        ));
    }
    if let Some(value) = super::StarlarkFilesToRunProvider::from_value(value) {
        return Some((
            slug_build_api_v2::ProviderIdentity::builtin("FilesToRunProvider"),
            3,
            Some(&value.retained),
            Some(&FILES_TO_RUN_NAMES),
        ));
    }
    None
}
pub(crate) fn visit_provider_fields<'v>(
    value: starlark::values::Value<'v>,
    visitor: &mut dyn FnMut(&str, starlark::values::Value<'v>) -> Result<(), String>,
) -> Result<bool, String> {
    if let Some(value) = super::EmptyInstrumentedFiles::from_value(value) {
        value.visit_fields(visitor)?;
        return Ok(true);
    }
    if let Some(value) = super::BuiltinProviderView::from_value(value) {
        for (name, value) in value.fields.iter() {
            visitor(name, value.to_value())?;
        }
        return Ok(true);
    }
    if let Some(value) = super::StarlarkFilesToRunProvider::from_value(value) {
        let values = [
            value.executable,
            value.runfiles_manifest,
            value.repo_mapping_manifest,
        ];
        for (name, value) in FILES_TO_RUN_FIELDS.into_iter().zip(values) {
            visitor(name, value.to_value())?;
        }
        return Ok(true);
    }
    Ok(false)
}

/// The producer and original replay borrow exactly the same physical fields.
pub(crate) fn visit_original_provider_fields<'v>(
    value: starlark::values::Value<'v>,
    visitor: &mut dyn FnMut(&str, starlark::values::Value<'v>) -> Result<(), String>,
) -> Result<(), String> {
    if slug_loading_v2::provider::visit_starlark_provider_fields(value, visitor)?
        || visit_provider_fields(value, visitor)?
    {
        return Ok(());
    }
    Err("provider header has no matching borrowed field visitor".into())
}

#[cfg(test)]
mod runfiles_tests;
