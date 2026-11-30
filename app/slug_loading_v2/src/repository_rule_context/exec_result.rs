//! Immutable nominal result of a normal repository child exit.
use slug_bzlmod_v2::RepositoryExecuteResult;
use slug_bzlmod_v2::SelectedScratchProcessResult;

use super::*;
#[derive(Debug, Allocative)]
enum CapturedResult {
    Repository(RepositoryExecuteResult),
    Selected(SelectedScratchProcessResult),
}

#[derive(Debug, ProvidesStaticType, NoSerialize, Allocative)]
pub(crate) struct ExecResult {
    result: CapturedResult,
}
impl ExecResult {
    pub(super) fn new(result: RepositoryExecuteResult) -> Self {
        Self {
            result: CapturedResult::Repository(result),
        }
    }
    pub(crate) fn selected(result: SelectedScratchProcessResult) -> Self {
        Self {
            result: CapturedResult::Selected(result),
        }
    }

    fn output(&self) -> (i32, &[u8], &[u8]) {
        match &self.result {
            CapturedResult::Repository(result) => {
                (result.return_code(), result.stdout(), result.stderr())
            }
            CapturedResult::Selected(result) => {
                (result.return_code(), result.stdout(), result.stderr())
            }
        }
    }
}
impl fmt::Display for ExecResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "exec_result(return_code={})", self.output().0)
    }
}
starlark::starlark_simple_value!(ExecResult);
#[starlark_value(type = "exec_result")]
impl<'v> StarlarkValue<'v> for ExecResult {
    fn get_attr(&self, name: &str, heap: Heap<'v>) -> Option<Value<'v>> {
        let capture_text = |bytes: &[u8]| {
            let text = latin1_text(bytes);
            match &self.result {
                CapturedResult::Repository(_) => heap.alloc(text),
                CapturedResult::Selected(_) => heap.alloc_str_intern(&text).to_value(),
            }
        };
        match name {
            "return_code" => Some(heap.alloc(self.output().0)),
            "stdout" => Some(capture_text(self.output().1)),
            "stderr" => Some(capture_text(self.output().2)),
            _ => None,
        }
    }
    fn dir_attr(&self) -> Vec<String> {
        ["return_code", "stderr", "stdout"]
            .into_iter()
            .map(str::to_owned)
            .collect()
    }
}
