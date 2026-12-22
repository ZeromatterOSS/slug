//! Files read back by rules_rust 0.73.0's _generate_hub_and_spokes.
use slug_bzlmod_v2::SelectedScratchProcessResult;

pub(in crate::runtime::dice) fn verify_outputs(
    result: &SelectedScratchProcessResult,
) -> Result<usize, &'static str> {
    let prefix = result.prefix();
    let scratch = |i: usize| {
        prefix
            .process()
            .arguments()
            .get(i)
            .and_then(|arg| arg.scratch_path())
            .map(|p| p.relative())
            .ok_or("generate_output_operand")
    };
    // Both captures are sorted. Recognize only new, nonempty regular files
    // and bound distinct manifest references by the captured entry count.
    let entries = result.entries();
    let mut seen = vec![false; entries.len()];
    let mut file = |path: &str| {
        if prefix
            .entries()
            .binary_search_by(|entry| entry.path().relative().cmp(path))
            .is_ok()
        {
            return Err("generate_preexisting_output");
        }
        let i = entries
            .binary_search_by(|entry| entry.path().cmp(path))
            .map_err(|_| "generate_missing_output")?;
        if std::mem::replace(&mut seen[i], true) {
            return Err("generate_duplicate_output");
        }
        entries[i]
            .blob()
            .map(|blob| blob.bytes())
            .filter(|bytes| !bytes.is_empty())
            .ok_or("generate_invalid_output")
    };

    for index in [13, 15] {
        string_array(file(scratch(index)?)?, |_| Ok(()))?;
    }
    let packages = file(scratch(17)?)?;
    let root = format!("{}/slug_crates/", scratch(9)?);
    for name in ["BUILD.bazel", "alias_rules.bzl", "crates.bzl", "defs.bzl"] {
        file(&format!("{root}{name}"))?;
    }
    let nonempty = string_array(packages, |alias| {
        if matches!(alias, "" | "." | "..")
            || alias.contains(['/', '\\', '\0', ':'])
            || root.len() + alias.len() + "/BUILD.bazel".len()
                > prefix.policy().limits().max_path_bytes
        {
            return Err("generate_invalid_package");
        }
        file(&format!("{root}{alias}/BUILD.bazel"))?;
        Ok(())
    })?;
    if !nonempty {
        return Err("generate_empty_hub");
    }
    Ok(entries.len())
}

// One decoded string at a time, bounded by the scratch file limit. Leave
// string syntax and escapes to serde_json and consume the whole array.
pub(in crate::runtime::dice) fn string_array(
    bytes: &[u8],
    mut visit: impl FnMut(&str) -> Result<(), &'static str>,
) -> Result<bool, &'static str> {
    const INVALID: &str = "generate_invalid_manifest";
    fn trim(input: &str) -> &str {
        input.trim_start_matches([' ', '\t', '\r', '\n'])
    }
    let json = std::str::from_utf8(bytes).map_err(|_| INVALID)?;
    let mut rest = trim(trim(json).strip_prefix('[').ok_or(INVALID)?);
    let mut any = false;
    while !rest.starts_with(']') {
        if any {
            rest = trim(rest.strip_prefix(',').ok_or(INVALID)?);
        }
        let mut stream = serde_json::Deserializer::from_str(rest).into_iter::<String>();
        let value = stream.next().and_then(Result::ok).ok_or(INVALID)?;
        visit(&value)?;
        rest = trim(&rest[stream.byte_offset()..]);
        any = true;
    }
    if !trim(&rest[1..]).is_empty() {
        return Err(INVALID);
    }
    Ok(any)
}

#[test]
fn locked_generate_requires_whole_string_arrays() {
    let mut values = Vec::new();
    assert_eq!(
        string_array(br#" [ "a\u002fb", "c,]" ] "#, |value| {
            values.push(value.to_owned());
            Ok(())
        }),
        Ok(true)
    );
    assert_eq!(values, ["a/b", "c,]"]);
    assert_eq!(string_array(b"[]\n", |_| Ok(())), Ok(false));
    for bytes in [
        "",
        "null",
        "{}",
        "[null]",
        "[1]",
        "[[]]",
        "[\"a\",]",
        "[\"a\" \"b\"]",
        "[] []",
        "[",
        "[]\u{b}",
    ] {
        assert!(string_array(bytes.as_bytes(), |_| Ok(())).is_err());
    }
}

#[test]
fn locked_generate_requires_fresh_regular_hub_files_for_every_package() {
    use slug_bzlmod_v2::RepositoryEnvironmentSnapshot;
    use slug_bzlmod_v2::SelectedScratchCapturedBytes;
    use slug_bzlmod_v2::SelectedScratchCapturedEntry;
    use slug_bzlmod_v2::SelectedScratchOperandSpec as Arg;
    use slug_bzlmod_v2::SelectedScratchPolicy;
    use slug_bzlmod_v2::SelectedScratchPrefixBuilder;
    use slug_bzlmod_v2::SelectedScratchProcessSpec;
    use slug_workspace_v2::ImageChargedPath;

    use crate::runtime::dice::selected_tool_source::tests::Fixture;

    const HUB: &str = "slug_crates/hub_packages.json";
    const PKG: &str = "slug_crates/slug_crates/pkg/BUILD.bazel";
    let fixture =
        Fixture::new("def impl(ctx):\n    pass\next=module_extension(implementation=impl)\n");
    let resources = &fixture.runtime.scratch_resources;
    let check = |hub: &str, package: Option<&[u8]>, stale: bool, literal: bool| {
        let mut builder = SelectedScratchPrefixBuilder::new(
            ImageChargedPath::pin_existing(
                fixture.key.workspace().clone(),
                resources.descriptor_budget(),
            )
            .unwrap(),
            fixture.key.owner().clone(),
            SelectedScratchPolicy::plain(),
            resources,
        )
        .unwrap();
        if stale {
            let old = builder.path(PKG).unwrap();
            builder.file(&old, b"build", false).unwrap();
        }
        let paths = [
            (9, "slug_crates"),
            (13, "slug_crates/paths_to_track.json"),
            (15, "slug_crates/warnings_output.json"),
            (17, HUB),
        ]
        .map(|(i, name)| (i, builder.path(name).unwrap()));
        let mut args = [const { Arg::Literal("flag") }; 18];
        for (i, path) in &paths {
            args[*i] = Arg::Scratch(path);
        }
        if literal {
            args[17] = Arg::Literal(HUB);
        }
        let prefix = builder
            .finish(
                SelectedScratchProcessSpec {
                    arguments: &args,
                    cwd: "/__slug_module",
                    environment: &[],
                    timeout_seconds: 1,
                    quiet: true,
                },
                &RepositoryEnvironmentSnapshot::empty(),
            )
            .unwrap();
        let file = Some(b"build".as_slice());
        let rows = [
            ("", None),
            ("slug_crates", None),
            (HUB, Some(hub.as_bytes())),
            ("slug_crates/paths_to_track.json", Some(b"[]".as_slice())),
            ("slug_crates/slug_crates", None),
            ("slug_crates/slug_crates/BUILD.bazel", file),
            ("slug_crates/slug_crates/alias_rules.bzl", file),
            ("slug_crates/slug_crates/crates.bzl", file),
            ("slug_crates/slug_crates/defs.bzl", file),
            ("slug_crates/slug_crates/pkg", None),
            (PKG, package),
            ("slug_crates/warnings_output.json", Some(b"[]".as_slice())),
        ];
        let entries = rows
            .into_iter()
            .map(|(path, bytes)| SelectedScratchCapturedEntry {
                path: path.into(),
                mode: if bytes.is_some() { 0o644 } else { 0o755 },
                bytes: bytes.map(|b| SelectedScratchCapturedBytes::Owned(b.to_vec())),
            });
        let result = SelectedScratchProcessResult::capture(prefix, 0, &[], &[], entries).unwrap();
        verify_outputs(&result)
    };
    let hub = r#"["pkg"]"#;
    let file = Some(b"build".as_slice());
    assert_eq!(check(hub, file, false, false), Ok(12));
    assert_eq!(
        check(hub, file, true, false),
        Err("generate_preexisting_output")
    );
    assert_eq!(
        check(hub, file, false, true),
        Err("generate_output_operand")
    );
    assert!(check(hub, None, false, false).is_err());
    assert!(check(hub, Some(b""), false, false).is_err());
    for invalid in [
        "[]",
        r#"["pkg", "missing"]"#,
        r#"["pkg","pkg"]"#,
        r#"[".."]"#,
        r#"["\/pkg"]"#,
        r#"["pkg\\other"]"#,
        r#"["pkg\u002f.."]"#,
    ] {
        assert!(check(invalid, file, false, false).is_err());
    }
}
