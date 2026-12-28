//! Request-owned formatting over accepted Analysis values.

use std::cell::Cell;
use std::cell::RefCell;
use std::time::Duration;
use std::time::Instant;

use starlark::PrintHandler;
use starlark::PrintLocation;
use starlark::environment::GlobalsBuilder;
use starlark::environment::LibraryExtension;
use starlark::environment::Module;
use starlark::eval::Evaluator;
use starlark::eval::inspect_def;
use starlark::syntax::AstModule;
use starlark::syntax::Dialect;
use starlark::values::Heap;
use starlark::values::OwnedFrozenValue;
use starlark::values::Value;
use starlark::values::dict::AllocDict;
use starlark::values::dict::DictRef;
use starlark::values::list::ListRef;
use starlark::values::structs::StructRef;
use starlark::values::tuple::TupleRef;

use crate::ConfiguredNodeResult;
use crate::analysis_value::AnalysisConfiguredTargetValue;
use crate::analysis_value::AnalysisValueMaterializer;

pub const CQUERY_STARLARK_SOURCE_MAX_BYTES: usize = 64 * 1024;
const HEAP_BYTES: usize = 64 * 1024 * 1024;
const STREAM_BYTES: usize = 4 * 1024 * 1024;
const WORK_TIME: Duration = Duration::from_secs(30);
const STACK_DEPTH: usize = 50;
const MAX_ROWS: usize = 65_536;

pub struct CqueryStarlarkProgram {
    function: OwnedFrozenValue,
    setup_diagnostics: String,
}

#[starlark::starlark_module]
fn query_globals(builder: &mut GlobalsBuilder) {
    fn providers<'v>(target: Value<'v>, heap: Heap<'v>) -> starlark::Result<Value<'v>> {
        let budget = heap.execution_budget();
        if let Some(budget) = budget {
            budget.charge(1, 0)?;
        }
        let target = AnalysisConfiguredTargetValue::from_value(target).ok_or_else(|| {
            starlark::Error::new_other(anyhow::anyhow!("providers() requires a configured target"))
        })?;
        let entries = target.providers();
        let count = entries.len();
        if count == 0 {
            return Ok(Value::new_none());
        }
        if let Some(budget) = budget {
            return heap.alloc_budgeted_str_dict_from_rows(
                count,
                entries.map(|(identity, value)| {
                    let key = match identity.user_id() {
                        Some(id) => heap.alloc_budgeted_str_parts(&id.display_parts())?,
                        None => heap.alloc_budgeted_str(identity.name())?,
                    };
                    Ok((key, value.to_value()))
                }),
                budget,
            );
        }
        Ok(heap.alloc(AllocDict(entries.map(|(identity, value)| {
            let key = match identity.user_id() {
                Some(id) => heap.alloc_str(&id.to_string()),
                None => heap.alloc_str(identity.name()),
            };
            (key, value.to_value())
        }))))
    }
}

struct DiagnosticPrint<'a> {
    output: &'a RefCell<String>,
    exhausted: Cell<bool>,
}

impl<'a> DiagnosticPrint<'a> {
    fn new(output: &'a RefCell<String>) -> Self {
        Self {
            output,
            exhausted: Cell::new(false),
        }
    }

    fn check(&self) -> Result<(), &'static str> {
        if self.exhausted.get() {
            return Err("cquery formatter diagnostic byte limit exceeded");
        }
        Ok(())
    }
}

impl PrintHandler for DiagnosticPrint<'_> {
    fn println(&self, _: PrintLocation, text: &str) -> starlark::Result<()> {
        append_line(&mut self.output.borrow_mut(), text).map_err(|msg| {
            self.exhausted.set(true);
            starlark::Error::new_other(anyhow::anyhow!(msg))
        })
    }
}

fn append_line(output: &mut String, text: &str) -> Result<(), &'static str> {
    if text.len().saturating_add(1) > STREAM_BYTES.saturating_sub(output.len()) {
        return Err("cquery formatter output byte limit exceeded");
    }
    output.push_str(text);
    output.push('\n');
    Ok(())
}

fn check_work(module: &Module, start: Instant) -> Result<(), &'static str> {
    if start.elapsed() >= WORK_TIME {
        return Err("cquery formatter work time exceeded");
    }
    if module
        .heap()
        .allocated_bytes()
        .saturating_add(module.frozen_heap().allocated_bytes())
        > HEAP_BYTES
    {
        return Err("cquery formatter observed heap limit exceeded");
    }
    Ok(())
}

impl CqueryStarlarkProgram {
    pub fn compile(name: &str, source: &str) -> Result<Self, String> {
        if source.len() > CQUERY_STARLARK_SOURCE_MAX_BYTES {
            return Err("cquery formatter source byte limit exceeded".into());
        }
        let start = Instant::now();
        let module = Module::new();
        let diagnostics = RefCell::new(String::new());
        let ast = AstModule::parse(name, source.to_owned(), &Dialect::Standard)
            .map_err(|error| error.to_string())?;
        {
            let globals = GlobalsBuilder::extended_by(&[LibraryExtension::Print])
                .with(query_globals)
                .build();
            let printer = DiagnosticPrint::new(&diagnostics);
            let mut eval = Evaluator::new(&module);
            eval.set_print_handler(&printer);
            eval.set_max_callstack_size(STACK_DEPTH)
                .map_err(|error| error.to_string())?;
            eval.set_check_cancelled(Box::new(|| check_work(&module, start).is_err()));
            let result = eval.eval_module(ast, &globals);
            printer.check()?;
            result.map_err(|error| {
                check_work(&module, start)
                    .err()
                    .map_or_else(|| error.to_string(), str::to_owned)
            })?;
        }
        check_work(&module, start)?;
        let frozen = module
            .freeze()
            .map_err(|error| format!("{:#}", anyhow::Error::from(error)))?;
        let function = frozen
            .get("format")
            .map_err(|_| "file does not define 'format'".to_owned())?;
        let definition = inspect_def(function.value(), None)
            .ok_or_else(|| "'format' must be a Starlark function".to_owned())?;
        if definition.parameter_count() != 1 {
            return Err("'format' function must take exactly 1 argument".to_owned());
        }
        Ok(Self {
            function,
            setup_diagnostics: diagnostics.into_inner(),
        })
    }

    /// The two text streams share the command's budget across all ordered rows.
    pub fn render<'a>(
        &self,
        targets: impl Iterator<Item = (&'a ConfiguredNodeResult, &'a str)>,
    ) -> Result<(String, String), String> {
        let mut stdout = String::new();
        let stderr = RefCell::new(self.setup_diagnostics.clone());
        let printer = DiagnosticPrint::new(&stderr);
        let start = Instant::now();
        for (index, (target, label)) in targets.enumerate() {
            if index >= MAX_ROWS {
                return Err("cquery formatter row limit exceeded".into());
            }
            let module = Module::new();
            check_work(&module, start)?;
            let row = AnalysisValueMaterializer::new(module.frozen_heap())
                .cquery_target(target.key(), target.providers())?
                .to_value();
            let function = self.function.owned_value(module.frozen_heap());
            check_work(&module, start)?;
            let mut eval = Evaluator::new(&module);
            eval.set_print_handler(&printer);
            eval.set_max_callstack_size(STACK_DEPTH)
                .map_err(|error| error.to_string())?;
            eval.set_check_cancelled(Box::new(|| check_work(&module, start).is_err()));
            let result = eval.eval_function(function, &[row], &[]);
            check_work(&module, start)?;
            printer.check()?;
            match result {
                Ok(result) => append_result(&mut stdout, result, &module, start)?,
                Err(error) => {
                    let diagnostic =
                        format!("ERROR: Starlark evaluation error for {label}: {error}");
                    append_line(&mut stderr.borrow_mut(), &diagnostic)?;
                }
            }
        }
        Ok((stdout, stderr.into_inner()))
    }
}

fn append_result(
    stdout: &mut String,
    result: Value<'_>,
    module: &Module,
    start: Instant,
) -> Result<(), &'static str> {
    if let Some(text) = result.unpack_str() {
        return append_line(stdout, text);
    }
    // Charge expanded structure. Repeated references to a shared container
    // can make repr larger than the live objects.
    let mut remaining = STREAM_BYTES.saturating_sub(stdout.len()).saturating_sub(1);
    admit_repr(result, 0, &mut remaining, module, start)?;
    append_line(stdout, &result.to_str())
}

fn admit_repr<'v>(
    value: Value<'v>,
    depth: usize,
    budget: &mut usize,
    module: &Module,
    start: Instant,
) -> Result<(), &'static str> {
    check_work(module, start)?;
    if depth >= STACK_DEPTH {
        return Err("cquery formatter output depth limit exceeded");
    }
    fn charge(budget: &mut usize, bytes: usize) -> Result<(), &'static str> {
        *budget = budget
            .checked_sub(bytes)
            .ok_or("cquery formatter output byte limit exceeded")?;
        Ok(())
    }
    charge(budget, 8)?;
    let mut visit = |child| admit_repr(child, depth + 1, budget, module, start);
    if let Some(values) = ListRef::from_value(value) {
        values.iter().try_for_each(&mut visit)?;
    } else if let Some(values) = TupleRef::from_value(value) {
        values.iter().try_for_each(&mut visit)?;
    } else if let Some(values) = DictRef::from_value(value) {
        for (key, value) in values.iter() {
            visit(key)?;
            visit(value)?;
        }
    } else if let Some(fields) = StructRef::from_value(value) {
        for (name, value) in fields.iter() {
            admit_repr(name.to_value(), depth + 1, budget, module, start)?;
            admit_repr(value, depth + 1, budget, module, start)?;
        }
    } else if let Some(text) = value.unpack_str() {
        charge(budget, text.len().saturating_mul(6))?;
    } else {
        charge(budget, value.to_str().len())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use slug_build_api_v2::AnalysisValue;
    use slug_build_api_v2::DefaultInfo;
    use slug_build_api_v2::ProviderCollection;
    use slug_build_api_v2::ProviderId;
    use slug_build_api_v2::ProviderIdentity;
    use slug_build_api_v2::ProviderOccurrence;
    use slug_build_api_v2::ProviderValue;
    use slug_identity_v2::CanonicalLabel;
    use starlark::eval::ExecutionBudget;
    use starlark::values::list::AllocList;
    use starlark::values::tuple::AllocTuple;

    use super::*;
    use crate::ConfiguredNodeKey;

    #[test]
    fn cquery_providers_reuses_native_values_and_displayed_identity_keys() {
        let key = ConfiguredNodeKey::null(CanonicalLabel::parse("@@//pkg:target").unwrap());
        let id = ProviderId::new("@@repo+//rust/private:providers.bzl", "CrateInfo").unwrap();
        let providers = ProviderCollection::new(vec![
            ProviderValue::DefaultInfo(DefaultInfo::empty()),
            ProviderValue::Occurrence(ProviderOccurrence::new(
                ProviderIdentity::user(id.clone()),
                [("name", AnalysisValue::string("target"))],
            )),
        ])
        .unwrap();
        let globals = GlobalsBuilder::new().with(query_globals).build();
        for strict in [false, true] {
            let module = if strict {
                Module::new_with_execution_budget(Arc::new(
                    ExecutionBudget::new(100_000, 1 << 20, 16).with_bounded_attributes(),
                ))
            } else {
                Module::new()
            };
            let target = AnalysisValueMaterializer::new(module.frozen_heap())
                .cquery_target(&key, &providers)
                .unwrap();
            module.set("target", target.to_value());
            let ast = AstModule::parse(
                "providers.star",
                "providers(target)".to_owned(),
                &Dialect::Standard,
            )
            .unwrap();
            let result = Evaluator::new(&module).eval_module(ast, &globals).unwrap();
            let dict = DictRef::from_value(result).unwrap();
            let target = AnalysisConfiguredTargetValue::from_value(target.to_value()).unwrap();
            assert_eq!(dict.len(), target.providers().len());
            for ((key, value), (identity, native)) in dict.iter().zip(target.providers()) {
                let expected = identity
                    .user_id()
                    .map_or_else(|| identity.name().to_owned(), ToString::to_string);
                assert_eq!(key.unpack_str(), Some(expected.as_str()));
                assert!(value.ptr_eq(native.to_value()));
            }
            assert_eq!(
                dict.get_str(&id.to_string())
                    .unwrap()
                    .get_attr("name", module.heap())
                    .unwrap()
                    .unwrap()
                    .unpack_str(),
                Some("target"),
            );
        }
    }

    #[test]
    fn cquery_formatter_setup_validates_def_and_loader() {
        assert!(
            CqueryStarlarkProgram::compile("format.star", "def format(target): return target\n")
                .is_ok()
        );
        for (source, message) in [
            ("", "does not define 'format'"),
            ("format = len\n", "must be a Starlark function"),
            ("def format(x, y): return x\n", "exactly 1 argument"),
            ("load('format.bzl', 'format')\n", "load"),
        ] {
            let error = CqueryStarlarkProgram::compile("format.star", source)
                .err()
                .unwrap();
            assert!(error.contains(message), "{error}");
        }
    }

    #[test]
    fn cquery_formatter_renders_native_str_with_bounded_expanded_shape() {
        let module = Module::new();
        let mut text = String::new();
        let string = module.heap().alloc("x");
        let tuple = module
            .heap()
            .alloc(AllocTuple([string, module.heap().alloc(2)]));
        append_result(&mut text, tuple, &module, Instant::now()).unwrap();
        assert_eq!(text, "(\"x\", 2)\n");

        let mut shared = string;
        for _ in 0..24 {
            shared = module.heap().alloc(AllocList([shared, shared]));
        }
        let outcome = append_result(&mut text, shared, &module, Instant::now());
        assert_eq!(outcome, Err("cquery formatter output byte limit exceeded"));
        assert_eq!(text, "(\"x\", 2)\n");
    }
}
