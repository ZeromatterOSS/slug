//! Original one-argument callback, one deadline and ledger through final encoding.
use std::cell::Cell;
use std::cell::RefCell;
use std::fmt;
use std::mem::size_of;
use std::time::Duration;
use std::time::Instant;

use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::BuildInfoEvaluationContext;
use slug_build_api_v2::BuildInfoTransformError as Error;
use slug_build_api_v2::BuildInfoTransformKind;
use slug_build_api_v2::BuildInfoTransformRuntime;
use slug_build_api_v2::BuildInfoTransformSpec;
use slug_build_api_v2::CallableGlobalAccess;
use slug_build_api_v2::CallableParameterMode;
use slug_build_api_v2::published_value::PublishedNode;
use slug_build_api_v2::published_value::PublishedParameterRequirement;
use starlark::PrintHandler;
use starlark::PrintLocation;
use starlark::environment::Module;
use starlark::eval::Evaluator;
use starlark::values::OwnedFrozenValue;
use starlark::values::tuple::AllocTuple;
mod budget;
mod render;
use budget::Budget;
#[derive(Debug, Clone, Copy)]
struct Limits {
    heap: usize,
    timeout: Duration,
    stack: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            heap: 64 * 1024 * 1024,
            timeout: Duration::from_secs(30),
            stack: 50,
        }
    }
}
pub(in crate::starlark_rule) struct StarlarkBuildInfoRuntime {
    original: OwnedFrozenValue,
    limits: Limits,
}
impl fmt::Debug for StarlarkBuildInfoRuntime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StarlarkBuildInfoRuntime")
            .field("limits", &self.limits)
            .finish_non_exhaustive()
    }
}
impl StarlarkBuildInfoRuntime {
    pub(super) fn new(original: OwnedFrozenValue) -> Self {
        Self {
            original,
            limits: Limits::default(),
        }
    }
}
/// Check closed, catalogued C++ callbacks only. The original backend and its
/// descriptor share the exact frozen root pinned by the action publisher.
pub(crate) fn pinned_bazel_9_2_cc_renderer(spec: &BuildInfoTransformSpec) -> Option<()> {
    const CATALOG: &str = "bazel-9.2.0-8220c6198837d5c13d53fea211cf3282aa12408a";
    const PACKAGE: &str = "tools/build_defs/build_info";
    const FILE: &str = "bazel_cc_build_info.bzl";
    const PATH: &str = "tools/build_defs/build_info/bazel_cc_build_info.bzl";
    const SHA256: [u8; 32] = [
        0x72, 0xcc, 0x98, 0xdd, 0xc3, 0x9e, 0x4c, 0x7c, 0x66, 0xd2, 0x35, 0x41, 0xc7, 0xb1, 0x8e,
        0x10, 0xb7, 0x0f, 0xde, 0x60, 0x08, 0xe2, 0x88, 0x31, 0x44, 0x55, 0x4b, 0x74, 0x87, 0xe9,
        0x75, 0x14,
    ];
    // Signature offsets span the function name through its last parameter in
    // the exact upstream source. The tag is tied to the action's input role.
    let (name, parameter, span, template, version) = match spec.kind() {
        BuildInfoTransformKind::Info => (
            "_transform_info",
            "info_file_contents",
            (1149, 1183),
            "non_volatile_file.h.template",
            false,
        ),
        BuildInfoTransformKind::Version => (
            "_transform_version",
            "version_file_contents",
            (674, 714),
            "volatile_file.h.template",
            true,
        ),
    };
    let AnalysisArtifact::Source(label) = spec.template() else {
        return None;
    };
    if label.package().repo().as_str() != "bazel_tools"
        || label.package().package().as_str() != "tools/build_defs/build_info/templates"
        || label.target().as_str() != template
    {
        return None;
    }
    let callback = spec.callback();
    let runtime = callback.runtime_downcast_ref::<StarlarkBuildInfoRuntime>()?;
    let original = runtime.original.value().unpack_frozen()?.occurrence_key();
    let root = callback.published_callable();
    let arena = root.arena();
    if arena
        .originals()
        .anchored_occurrence(root.original_slot()?)?
        != original
    {
        return None;
    }
    let PublishedNode::Function(function) = root.node() else {
        return None;
    };
    let [input] = function.parameters.as_ref() else {
        return None;
    };
    let code = &function.code;
    if code.name.as_str() != name
        || (code.definition.start, code.definition.end) != span
        || input.name.as_str() != parameter
        || input.mode != CallableParameterMode::PositionalOrNamed
        || input.requirement != PublishedParameterRequirement::Required
        || input.annotation.is_some()
        || function.return_annotation.is_some()
        || !function.capture_names.is_empty()
        || !arena.edges(function.captures).ok()?.is_empty()
    {
        return None;
    }
    // Publication compared the original compiled CodeMap with this tracked
    // source row. The closed callbacks have no authored loads or retained cells.
    let source = code.source.data();
    let module = &source.root;
    let (catalog, path, _) = module.source.builtin_repository_coordinate()?;
    let observed = source.reachable.first()?;
    if catalog != CATALOG
        || path != PATH
        || module.label.package().repo().as_str() != "bazel_tools"
        || module.label.package().package().as_str() != PACKAGE
        || module.label.target().as_str() != FILE
        || !source.direct_children.is_empty()
        || observed.identity != *module
        || observed.source_digest != SHA256
    {
        return None;
    }
    let dependencies = arena.edges(code.dependencies).ok()?;
    if dependencies.len() > 32 || code.globals.len() > 1 {
        return None;
    }
    let native_fail = |node: &PublishedNode| {
        matches!(node, PublishedNode::Intrinsic(intrinsic)
            if intrinsic.api.canonical() == "starlark.universe.fail"
                && intrinsic.api.version() == 1
                && intrinsic.receiver.is_none()
                && intrinsic.return_annotation.is_none())
    };
    let mut saw_fail = false;
    for edge in dependencies.iter() {
        let dependency = arena.resolve(edge).ok()?;
        match dependency.node() {
            PublishedNode::Leaf(leaf) if leaf.scalar().is_some() => {}
            node if version && native_fail(node) => saw_fail = true,
            _ => return None,
        }
    }
    for global in &*code.globals {
        if !version
            || global.name.as_str() != "fail"
            || global.access != CallableGlobalAccess::Read
            || !native_fail(arena.resolve(global.value?).ok()?.node())
        {
            return None;
        }
        saw_fail = true;
    }
    (saw_fail == version).then_some(())
}

struct Printer<'a> {
    context: &'a dyn BuildInfoEvaluationContext,
    budget: &'a RefCell<Budget>,
    error: RefCell<Option<Error>>,
}
impl PrintHandler for Printer<'_> {
    fn println(&self, _: PrintLocation, text: &str) -> starlark::Result<()> {
        let paid = self.budget.borrow_mut().pay(1, text.len());
        paid.and_then(|()| self.context.print(text))
            .map_err(|error| {
                *self.error.borrow_mut() = Some(error);
                starlark::Error::new_other(anyhow::anyhow!("build-info print refused"))
            })
    }
}
impl BuildInfoTransformRuntime for StarlarkBuildInfoRuntime {
    fn render(
        &self,
        status: &[u8],
        template: &[u8],
        context: &dyn BuildInfoEvaluationContext,
    ) -> Result<Vec<u8>, Error> {
        let ledger = RefCell::new(Budget::default());
        ledger.borrow_mut().pay(
            16,
            size_of::<Module>()
                + size_of::<Evaluator<'_, '_, '_>>()
                + size_of::<Budget>()
                + 32 * size_of::<usize>(),
        )?;
        let start = Instant::now();
        let module = Module::new();
        let stopped = Cell::new(None);
        let check = || {
            let reason = if context.is_cancelled() {
                Some(0)
            } else if start.elapsed() >= self.limits.timeout {
                Some(1)
            } else if module
                .heap()
                .allocated_bytes()
                .saturating_add(module.frozen_heap().allocated_bytes())
                > self.limits.heap
            {
                Some(2)
            } else {
                None
            };
            if let Some(reason) = reason {
                stopped.set(Some(reason));
            }
            match stopped.get() {
                Some(0) => Err(Error::Cancelled),
                Some(1) => Err(Error::Limit("cooperative wall time".into())),
                Some(_) => Err(Error::Limit("cooperative observed heap".into())),
                None => Ok(()),
            }
        };
        let run = || -> Result<Vec<u8>, Error> {
            check()?;
            let input = render::input_dict(status, &module, &ledger, &check)?;
            ledger
                .borrow_mut()
                .pay(6, 8 * size_of::<starlark::values::Value>())?;
            let original = self.original.owned_value(module.frozen_heap());
            module.set(
                "__slug_build_info_roots",
                module.heap().alloc(AllocTuple([original, input])),
            );
            let printer = Printer {
                context,
                budget: &ledger,
                error: RefCell::new(None),
            };
            let mut evaluator = Evaluator::new(&module);
            evaluator.set_print_handler(&printer);
            evaluator
                .set_max_callstack_size(self.limits.stack)
                .map_err(|e| budget::callback_error(&ledger, context, e))?;
            evaluator.set_check_cancelled(Box::new(|| check().is_err()));
            let result = evaluator
                .eval_function(original, &[input], &[])
                .map_err(|e| {
                    let print_error = printer.error.borrow_mut().take();
                    print_error
                        .or_else(|| check().err())
                        .unwrap_or_else(|| budget::callback_error(&ledger, context, e))
                })?;
            check()?;
            render::output(result, template, &ledger, &check)
        };
        match run() {
            Ok(bytes) => Ok(bytes),
            Err(error) => {
                let error = budget::contextualize(&ledger, context, error);
                ledger.borrow_mut().failed = true;
                Err(error)
            }
        }
    }
}
#[cfg(test)]
mod tests;
