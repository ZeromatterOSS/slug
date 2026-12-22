//! Check the owner certificate against the locked rules_rust 0.73.0 calls
//! in crate_universe/extensions.bzl and the same Generate capture.
use sha2::Digest;
use sha2::Sha256;
use slug_bzlmod_v2::OverrideAttributeKey as Key;
use slug_bzlmod_v2::OverrideAttributeValue as Value;
use slug_bzlmod_v2::RepoRuleId;
use slug_bzlmod_v2::RepoSpec;
use slug_bzlmod_v2::SelectedScratchProcessResult;
use slug_identity_v2::CanonicalLabel;
use slug_loading_v2::HostSelectedExtensionOwnerCertificate;
use slug_workspace_v2::FileContentDigest;

use super::outputs::string_array;

const LOCK: &str = "b5283ccdc92dd10bfd778d3fb65495ebbaf123cc60238dc94b5898276eb6b570";
const SOURCES: &str = "add27a4939bfb589e61376c7898044e15ea5aa09fef3ad42bf4d60997cdaef10";
const SPOKES: usize = 454;
const FIELD_LIMIT: usize = 256;
type Source<'a> = [&'a str; 5];
type Verdict = Result<(), &'static str>;

pub(in crate::runtime::dice) fn verify_repositories(
    certificate: &HostSelectedExtensionOwnerCertificate,
    result: &SelectedScratchProcessResult,
    lock: FileContentDigest,
) -> Verdict {
    if lock.size_bytes() != 800_242 || hex::encode(lock.sha256()) != LOCK {
        return Err("unexpected_cargo_bazel_lock");
    }
    let prefix = result.prefix();
    let repos = certificate.iter();
    if prefix.process_index() != 1
        || prefix.owner().unique_name().as_str() != "rules_rust++crate"
        || repos.len() != SPOKES + 1
    {
        return Err("unexpected_crate_owner");
    }
    let rule = |file: &str, name: &str| RepoRuleId {
        bzl_file: CanonicalLabel::parse(file).unwrap(),
        rule_name: name.into(),
    };
    let hub = rule(
        "@@rules_rust+//crate_universe/private:crates_vendor.bzl",
        "crates_vendor_remote_repository",
    );
    let http = rule(
        "@@bazel_tools//tools/build_defs/repo:http.bzl",
        "http_archive",
    );
    let git = rule(
        "@@bazel_tools//tools/build_defs/repo:git.bzl",
        "git_repository",
    );

    // Each generated file may back one attribute only. The sorted native
    // capture and its predecessor already enforce path and payload limits.
    let mut seen = vec![false; result.entries().len()];
    let mut check = |file: &str, text: &str| {
        let path = format!("slug_crates/slug_crates/{file}");
        let index = result
            .entries()
            .binary_search_by(|e| e.path().cmp(&path))
            .map_err(|_| "missing_crate_file")?;
        if std::mem::replace(&mut seen[index], true)
            || prefix
                .entries()
                .binary_search_by(|e| e.path().relative().cmp(&path))
                .is_ok()
        {
            return Err("reused_crate_file");
        }
        let blob = result.entries()[index].blob().ok_or("invalid_crate_file")?;
        check_body(blob.bytes(), text)
    };

    let mut sources = Vec::with_capacity(SPOKES);
    let mut found_hub = false;
    let mut found_git = false;
    for (canonical, spec, name, mapping) in repos {
        if name.len() > FIELD_LIMIT
            || canonical.as_str().strip_prefix("rules_rust++crate+") != Some(name)
            || mapping.context_repo() != canonical
            || mapping.entries().get(name) != Some(canonical)
        {
            return Err("crate_repository_identity");
        }
        if name == "slug_crates" {
            if found_hub || spec.rule_id != hub || spec.attributes.len() != 1 {
                return Err("crate_hub_rule");
            }
            found_hub = true;
            let contents = spec.attributes.get("contents").ok_or("missing_crate_hub")?;
            let manifest = result
                .entry("slug_crates/hub_packages.json")
                .and_then(|e| e.blob())
                .ok_or("missing_hub_manifest")?;
            check_hub(contents, manifest.bytes(), &mut check)?;
            continue;
        }
        let suffix = name
            .strip_prefix("slug_crates__")
            .ok_or("crate_spoke_name")?;
        let strip = text(spec, "strip_prefix")?;
        if strip.len() > FIELD_LIMIT || sources.len() >= SPOKES {
            return Err("crate_spoke_bound");
        }
        let (row, file) = if spec.rule_id == http {
            let Some(Value::Iterable(urls)) = spec.attributes.get("urls") else {
                return Err("crate_http_urls");
            };
            let [Value::String(url)] = urls.as_ref() else {
                return Err("crate_http_urls");
            };
            if spec.attributes.len() != 6
                || spec.attributes.get("remote_patch_strip") != Some(&Value::Int(1))
                || text(spec, "type")? != "tar.gz"
                || !suffix
                    .bytes()
                    .eq(strip.bytes().map(|b| if b == b'+' { b'-' } else { b }))
            {
                return Err("crate_http_rule");
            }
            // Only the repository name rewrites '+'. The BUILD filename
            // and HTTP strip prefix keep the lockfile's original version.
            (
                [name, "Http", url.as_str(), text(spec, "sha256")?, strip],
                strip,
            )
        } else if spec.rule_id == git && !found_git {
            if spec.attributes.len() != 5
                || spec.attributes.get("init_submodules") != Some(&Value::Bool(true))
            {
                return Err("crate_git_rule");
            }
            found_git = true;
            // The sole locked Git crate has no version build metadata.
            (
                [
                    name,
                    "Git",
                    text(spec, "remote")?,
                    text(spec, "commit")?,
                    strip,
                ],
                suffix,
            )
        } else {
            return Err("crate_spoke_rule");
        };
        check(
            &format!("BUILD.{file}.bazel"),
            text(spec, "build_file_content")?,
        )?;
        sources.push(row);
    }
    if !found_hub || !found_git || sources.len() != SPOKES || inventory(&mut sources)? != SOURCES {
        return Err("locked_crate_inventory");
    }
    Ok(())
}

fn text<'a>(spec: &'a RepoSpec, key: &str) -> Result<&'a str, &'static str> {
    match spec.attributes.get(key) {
        Some(Value::String(value)) => Ok(value.as_str()),
        _ => Err("crate_string_attribute"),
    }
}

// module_ctx.read maps each byte to the corresponding Latin-1 code point.
fn check_body(bytes: &[u8], text: &str) -> Verdict {
    if bytes.is_empty() || !bytes.iter().copied().map(char::from).eq(text.chars()) {
        return Err("changed_crate_file");
    }
    Ok(())
}

fn check_hub(
    contents: &Value,
    manifest: &[u8],
    mut check: impl FnMut(&str, &str) -> Verdict,
) -> Verdict {
    let Value::Map(contents) = contents else {
        return Err("invalid_crate_hub");
    };
    let mut files = contents.iter();
    let mut next = |expected: &str| match files.next() {
        Some((Key::String(path), Value::String(body))) if path == expected => check(expected, body),
        _ => Err("unexpected_hub_file"),
    };
    for name in ["BUILD.bazel", "alias_rules.bzl", "crates.bzl", "defs.bzl"] {
        next(name)?;
    }
    // The launch receipt already verified each alias as one path component.
    if !string_array(manifest, |alias| {
        if alias.len() > 4096 {
            return Err("hub_package_bound");
        }
        next(&format!("{alias}/BUILD.bazel"))
    })? || files.next().is_some()
    {
        return Err("unexpected_hub_contents");
    }
    Ok(())
}

// To reproduce SOURCES, skip Cargo.Bazel.lock crates with null repository.
// Sort by generated name. Frame each UTF-8 field with a big-endian u32 length:
// slug_crates__{name}-{version with '+' replaced by '-'}, Http or Git,
// url or remote, sha256 or commitish.Rev, raw name-version or Git strip_prefix.
fn inventory(rows: &mut [Source<'_>]) -> Result<String, &'static str> {
    rows.sort_unstable_by(|a, b| a[0].cmp(b[0]));
    if rows.windows(2).any(|pair| pair[0][0] == pair[1][0]) {
        return Err("duplicate_crate_spoke");
    }
    let mut digest = Sha256::new();
    digest.update(b"slug-locked-crate-sources-v1\0");
    for row in rows {
        for field in row {
            if field.len() > FIELD_LIMIT {
                return Err("crate_source_bound");
            }
            digest.update((field.len() as u32).to_be_bytes());
            digest.update(field.as_bytes());
        }
    }
    Ok(hex::encode(digest.finalize()))
}

#[test]
fn locked_repositories_reject_missing_duplicate_and_replaced_spokes() {
    let a = ["slug_crates__a-1", "Http", "url", "sha", "a-1"];
    let b = ["slug_crates__b-2", "Git", "remote", "commit", "path"];
    let pin = "cc9f20e17a5de892a52f2116c457376cbe1cce7d3089c309715646180f23407e";
    assert_eq!(inventory(&mut [b, a]).unwrap(), pin);
    assert_ne!(inventory(&mut [a]).unwrap(), pin);
    let mut duplicate = b;
    duplicate[0] = a[0];
    assert_eq!(inventory(&mut [a, duplicate]), Err("duplicate_crate_spoke"));
    for index in 0..b.len() {
        let mut replacement = b;
        replacement[index] = "changed";
        assert_ne!(inventory(&mut [a, replacement]).unwrap(), pin);
    }
    let mut unframed = b;
    unframed[2] = "remotec";
    unframed[3] = "ommit";
    assert_ne!(inventory(&mut [a, unframed]).unwrap(), pin);
}

#[test]
fn locked_repositories_match_ordered_hub_manifest_and_latin1_reads() {
    let paths = [
        "BUILD.bazel",
        "alias_rules.bzl",
        "crates.bzl",
        "defs.bzl",
        "a/BUILD.bazel",
        "b/BUILD.bazel",
    ];
    let contents = Value::Map(std::sync::Arc::new(
        paths
            .into_iter()
            .map(|path| (Key::String(path.into()), Value::String(path.into())))
            .collect(),
    ));
    let verify = |manifest: &[u8]| {
        check_hub(&contents, manifest, |name, body| {
            check_body(name.as_bytes(), body)
        })
    };
    assert_eq!(verify(br#"["a","b"]"#), Ok(()));
    for manifest in [
        r#"["a"]"#,
        r#"["a","a"]"#,
        r#"["b","a"]"#,
        r#"["a","b","c"]"#,
    ] {
        assert!(verify(manifest.as_bytes()).is_err());
    }
    assert!(
        check_hub(&contents, br#"["a","b"]"#, |_, body| check_body(
            b"other", body
        ))
        .is_err()
    );
    assert_eq!(check_body(&[0xe9], "é"), Ok(()));
    assert!(check_body("é".as_bytes(), "é").is_err());
    assert!(check_body(&[], "").is_err());
}
