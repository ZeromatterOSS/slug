//! The locked, non-repin branch of rules_rust's generate_utils.bzl.
use super::*;

impl Comparison {
    pub(in crate::runtime::dice) async fn compare_generate(
        &self,
        ctx: &mut DiceComputations<'_>,
        observed: &ObservedSelectedExtensionScratchPrefix,
    ) -> Verdict {
        self.expected.compare_locked_generate(observed)?;
        let prefix = observed.prefix();
        let arguments = prefix.process().arguments();
        if !generate_shape(arguments.len(), |i| {
            let arg = &arguments[i];
            (
                genuine_root::operand_kind(arg),
                arg.scratch_path()
                    .map_or_else(|| arg.spelling(), |p| p.relative()),
            )
        }) {
            return Err("locked_generate_grammar");
        }
        let query = prefix.predecessor().ok_or("missing_query")?;
        let first = query.prefix();
        if first.owner() != prefix.owner()
            || first.process_index() != 0
            || first.predecessor().is_some()
            || query.return_code() != 0
            || !query.stdout().is_empty()
            || !query.stderr().is_empty()
        {
            return Err("unexpected_query_result");
        }
        // Generator, serialized inputs, lock and host tools must be unchanged.
        let prior = first.process().arguments();
        for (old, new) in [(0, 0), (5, 5), (7, 7), (3, 19), (9, 21), (11, 23)] {
            if prior.get(old) != Some(&arguments[new]) {
                return Err("changed_query_operand");
            }
        }
        for i in [5, 7] {
            let path = arguments[i].scratch_path().ok_or("missing_scratch_path")?;
            let captured = query.entries().iter().find(|e| e.path() == path.relative());
            if !unchanged_input(
                file(first, path),
                captured.and_then(|e| Some((e.mode(), e.blob()?.bytes()))),
                file(prefix, path),
            ) {
                return Err("changed_scratch_input");
            }
        }
        check_root_input(ctx, observed, 3, "Cargo.lock", false).await?;
        check_root_input(ctx, observed, 11, "MODULE.bazel", true).await?;
        check_root_input(ctx, observed, 19, "Cargo.Bazel.lock", false).await?;
        check_tools(ctx, observed, 21, 23).await
    }
}

fn file<'a>(
    prefix: &'a slug_bzlmod_v2::SelectedScratchPrefix,
    path: &slug_bzlmod_v2::SelectedScratchPath,
) -> Option<(u32, &'a [u8])> {
    let entry = prefix.entries().iter().find(|e| e.path() == path)?;
    Some((entry.mode(), entry.blob()?.bytes()))
}

// A path can be overwritten twice, once in Query and once during replay.
fn unchanged_input(
    before: Option<(u32, &[u8])>,
    captured: Option<(u32, &[u8])>,
    resumed: Option<(u32, &[u8])>,
) -> bool {
    before.is_some() && before == captured && captured == resumed
}

#[test]
fn locked_generate_rejects_same_path_replacements() {
    let old = Some((0o644, b"json".as_slice()));
    assert!(unchanged_input(old, old, old));
    for changed in [
        None,
        Some((0o600, b"json".as_slice())),
        Some((0o644, b"Json")),
    ] {
        assert!(!unchanged_input(old, changed, old));
        assert!(!unchanged_input(old, old, changed));
    }
    assert!(!unchanged_input(None, None, None));
}

fn generate_shape<'a>(length: usize, operand: impl Fn(usize) -> (u8, &'a str)) -> bool {
    length == 24
        && operand(0).0 == 1
        && [3, 11, 19, 21, 23].into_iter().all(|i| operand(i).0 == 2)
        && [
            (1, "generate"),
            (2, "--cargo-lockfile"),
            (4, "--config"),
            (6, "--splicing-manifest"),
            (8, "--repository-dir"),
            (10, "--nonhermetic-root-bazel-workspace-dir"),
            (12, "--paths-to-track"),
            (14, "--warnings-output-path"),
            (16, "--hub-packages-output-path"),
            (18, "--lockfile"),
            (20, "--cargo"),
            (22, "--rustc"),
        ]
        .into_iter()
        .all(|(i, text)| operand(i) == (0, text))
        && [
            (5, "slug_crates/config.json"),
            (7, "slug_crates/splicing_manifest.json"),
            (9, "slug_crates"),
            (13, "slug_crates/paths_to_track.json"),
            (15, "slug_crates/warnings_output.json"),
            (17, "slug_crates/hub_packages.json"),
        ]
        .into_iter()
        .all(|(i, path)| operand(i) == (1, path))
}

#[test]
fn locked_generate_requires_exact_typed_inputs_and_outputs() {
    let words = [
        "generator",
        "generate",
        "--cargo-lockfile",
        "lock",
        "--config",
        "slug_crates/config.json",
        "--splicing-manifest",
        "slug_crates/splicing_manifest.json",
        "--repository-dir",
        "slug_crates",
        "--nonhermetic-root-bazel-workspace-dir",
        "root",
        "--paths-to-track",
        "slug_crates/paths_to_track.json",
        "--warnings-output-path",
        "slug_crates/warnings_output.json",
        "--hub-packages-output-path",
        "slug_crates/hub_packages.json",
        "--lockfile",
        "bzl_lock",
        "--cargo",
        "cargo",
        "--rustc",
        "rustc",
    ];
    let at = |i| {
        let kind = match i {
            0 | 5 | 7 | 9 | 13 | 15 | 17 => 1,
            3 | 11 | 19 | 21 | 23 => 2,
            _ => 0,
        };
        (kind, words[i])
    };
    assert!(generate_shape(words.len(), at));
    for n in [23, 25, 27] {
        assert!(!generate_shape(n, at));
    }
    for index in 0..words.len() {
        assert!(!generate_shape(words.len(), |i| {
            let (kind, text) = at(i);
            (if index == i { (kind + 1) % 3 } else { kind }, text)
        }));
    }
    for (index, value) in [(18, "--repin"), (13, words[15]), (9, "another_repo")] {
        assert!(!generate_shape(words.len(), |i| {
            (at(i).0, if i == index { value } else { words[i] })
        }));
    }
}
