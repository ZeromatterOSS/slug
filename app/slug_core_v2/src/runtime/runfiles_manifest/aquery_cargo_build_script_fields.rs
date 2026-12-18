//! Declared CargoBuildScriptRun field comparison for rules_rust 0.73.0.

use std::collections::BTreeSet;

pub(super) const MAX_FIELDS: usize = 65_536;
pub(super) const MAX_FIELD_BYTES: usize = 4 << 20;
pub(super) const OWNER: &str = "@@//app/slug_reapi_cache_v2:build_script";
pub(super) const FAMILY: &str = "CargoBuildScriptRun";

/// Both sides use the same pairing coordinates after the declared edge check.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum FieldArtifactId<'a> {
    Produced { action: usize, output: usize },
    Source(&'a str),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum FieldArtifactKind {
    File,
    Directory,
    Other,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct FieldArtifact<'a> {
    pub(super) path: &'a str,
    pub(super) id: FieldArtifactId<'a>,
    pub(super) kind: FieldArtifactKind,
}

pub(super) struct DeclaredSpawnFields<'a> {
    pub(super) argv: &'a [String],
    pub(super) fixed: &'a [(String, String)],
    /// Exact side-local exec paths, sorted and unique, from declared memberships.
    pub(super) inputs: &'a [FieldArtifact<'a>],
    pub(super) outputs: &'a [FieldArtifact<'a>],
    pub(super) primary: FieldArtifactId<'a>,
}

pub(super) struct CapturedArtifact {
    pub(super) path: String,
    pub(super) kind: FieldArtifactKind,
    /// None identifies an admitted source in this side's exact input closure.
    pub(super) producer: Option<(usize, usize)>,
}

pub(super) struct CapturedSpawnFields {
    pub(super) action: usize,
    pub(super) primary: usize,
    pub(super) argv: Vec<String>,
    pub(super) fixed: Vec<(String, String)>,
    pub(super) inputs: Vec<CapturedArtifact>,
    pub(super) outputs: Vec<CapturedArtifact>,
}

impl CapturedSpawnFields {
    pub(super) fn with_fields<T>(
        &self,
        counterparts: Option<&[usize]>,
        use_fields: impl FnOnce(&DeclaredSpawnFields<'_>) -> T,
    ) -> Result<T, &'static str> {
        let action = |ordinal| match counterparts {
            Some(pairs) => pairs
                .get(ordinal)
                .copied()
                .ok_or("artifact producer is not paired"),
            None => Ok(ordinal),
        };
        fn project<'a>(
            artifacts: &'a [CapturedArtifact],
            action: &impl Fn(usize) -> Result<usize, &'static str>,
        ) -> Result<Vec<FieldArtifact<'a>>, &'static str> {
            let mut projected = Vec::with_capacity(artifacts.len());
            for artifact in artifacts {
                let id = match artifact.producer {
                    Some((producer, output)) => FieldArtifactId::Produced {
                        action: action(producer)?,
                        output,
                    },
                    None => FieldArtifactId::Source(artifact.path.as_str()),
                };
                projected.push(FieldArtifact {
                    path: artifact.path.as_str(),
                    id,
                    kind: artifact.kind,
                });
            }
            projected.sort_unstable_by(|left, right| left.path.cmp(right.path));
            Ok(projected)
        }
        let inputs = project(&self.inputs, &action)?;
        let outputs = project(&self.outputs, &action)?;
        Ok(use_fields(&DeclaredSpawnFields {
            argv: &self.argv,
            fixed: &self.fixed,
            inputs: &inputs,
            outputs: &outputs,
            primary: FieldArtifactId::Produced {
                action: action(self.action)?,
                output: self.primary,
            },
        }))
    }
}

#[derive(Debug, Eq, PartialEq)]
pub(super) struct FieldIssue {
    pub(super) section: &'static str,
    pub(super) ordinal: usize,
    pub(super) reason: &'static str,
}

#[derive(Debug, Default, Eq, PartialEq)]
pub(super) struct FieldComparison {
    pub(super) ordered_argv_equal: bool,
    pub(super) matched: usize,
    pub(super) differing: usize,
    pub(super) unsupported: usize,
    pub(super) first_issue: Option<FieldIssue>,
}

impl FieldComparison {
    fn unsupported(&mut self, issue: FieldIssue) {
        self.unsupported += 1;
        self.first_issue.get_or_insert(issue);
    }

    fn compare<T: PartialEq>(&mut self, section: &'static str, left: &[T], right: &[T]) {
        for ordinal in 0..left.len().max(right.len()) {
            if left.get(ordinal) == right.get(ordinal) {
                self.matched += 1;
            } else {
                self.differing += 1;
                self.first_issue.get_or_insert(FieldIssue {
                    section,
                    ordinal,
                    reason: "field differs or is absent",
                });
            }
        }
    }

    fn compare_environment(&mut self, left: &[(&str, Word<'_>)], right: &[(&str, Word<'_>)]) {
        let section = "fixed_environment";
        for ordinal in 0..left.len().max(right.len()) {
            match (left.get(ordinal), right.get(ordinal)) {
                (Some((left_key, Word::Opaque(left))), Some((right_key, Word::Opaque(right))))
                    if left_key == right_key && left != right =>
                {
                    self.unsupported(FieldIssue {
                        section,
                        ordinal,
                        reason: "opaque fixed environment value differs",
                    });
                }
                (left, right) if left == right => self.matched += 1,
                _ => {
                    self.differing += 1;
                    self.first_issue.get_or_insert(FieldIssue {
                        section,
                        ordinal,
                        reason: "field differs or is absent",
                    });
                }
            }
        }
    }
}

#[derive(Default)]
struct ProjectionBudget {
    bytes: usize,
}

impl ProjectionBudget {
    fn charge(&mut self, bytes: usize) -> Option<()> {
        self.bytes = self
            .bytes
            .checked_add(bytes)
            .filter(|total| *total <= MAX_FIELD_BYTES)?;
        Some(())
    }
}

fn validate_fields(fields: &DeclaredSpawnFields<'_>) -> Option<()> {
    let mut budget = ProjectionBudget::default();
    for artifacts in [fields.inputs, fields.outputs] {
        if artifacts.len() > MAX_FIELDS
            || artifacts
                .windows(2)
                .any(|pair| pair[0].path >= pair[1].path)
        {
            return None;
        }
        for artifact in artifacts {
            if artifact.path.is_empty() || artifact.path.contains('\0') {
                return None;
            }
            budget.charge(artifact.path.len())?;
        }
    }
    if fields.argv.len() > MAX_FIELDS || fields.fixed.len() > MAX_FIELDS {
        return None;
    }
    for word in fields.argv {
        if word.contains('\0') {
            return None;
        }
        budget.charge(word.len())?;
    }
    for (key, value) in fields.fixed {
        if key.contains(['=', '\0']) || value.contains('\0') {
            return None;
        }
        budget.charge(key.len())?;
        budget.charge(value.len())?;
    }
    Some(())
}

fn artifact<'a>(
    artifacts: &[FieldArtifact<'a>],
    path: &str,
    kind: Option<FieldArtifactKind>,
) -> Option<FieldArtifact<'a>> {
    let index = artifacts.binary_search_by(|row| row.path.cmp(path)).ok()?;
    let artifact = artifacts[index];
    kind.is_none_or(|kind| artifact.kind == kind)
        .then_some(artifact)
}

#[derive(Debug, Eq, PartialEq)]
enum Word<'a> {
    Literal(&'a str),
    Opaque(&'a str),
    Path(&'static str, FieldArtifactId<'a>),
    PathWithSuffix(
        &'static str,
        FieldArtifactId<'a>,
        FieldArtifactKind,
        &'a str,
    ),
    RustSysroot {
        tools: [FieldArtifactId<'a>; 2],
        flags: Option<&'a str>,
    },
}

struct Argv<'a> {
    words: Vec<Word<'a>>,
    runfiles: FieldArtifact<'a>,
}

struct ArgvProjection<'a, 's> {
    fields: &'s DeclaredSpawnFields<'a>,
    words: Vec<Word<'a>>,
    outputs: BTreeSet<FieldArtifactId<'a>>,
}

impl<'a> ArgvProjection<'a, '_> {
    fn issue(&self, reason: &'static str) -> FieldIssue {
        FieldIssue {
            section: "argv",
            ordinal: self.words.len(),
            reason,
        }
    }

    fn read(&self, prefix: &str) -> Result<&'a str, FieldIssue> {
        self.fields
            .argv
            .get(self.words.len())
            .and_then(|word| word.strip_prefix(prefix))
            .ok_or_else(|| self.issue("missing or unmodeled CargoBuildScriptRun operand"))
    }

    fn read_literal(&mut self, prefix: &str) -> Result<(), FieldIssue> {
        self.read(prefix)?;
        self.words
            .push(Word::Literal(&self.fields.argv[self.words.len()]));
        Ok(())
    }

    fn read_path(
        &mut self,
        prefix: &'static str,
        output: bool,
        kind: FieldArtifactKind,
    ) -> Result<FieldArtifact<'a>, FieldIssue> {
        let path = self.read(prefix)?;
        let paths = if output {
            self.fields.outputs
        } else {
            self.fields.inputs
        };
        let found = artifact(paths, path, Some(kind))
            .ok_or_else(|| self.issue("operand has no exact artifact of its declared kind"))?;
        if output
            && (!matches!(found.id, FieldArtifactId::Produced { .. })
                || !self.outputs.insert(found.id))
        {
            return Err(self.issue("output operand lacks a unique producer coordinate"));
        }
        self.words.push(Word::Path(prefix, found.id));
        Ok(found)
    }

    fn has_prefix(&self, prefix: &str) -> bool {
        self.fields
            .argv
            .get(self.words.len())
            .is_some_and(|word| word.starts_with(prefix))
    }
}

fn project_argv<'a>(fields: &DeclaredSpawnFields<'a>) -> Result<Argv<'a>, FieldIssue> {
    use FieldArtifactKind::Directory;
    use FieldArtifactKind::File;
    let mut argv = ArgvProjection {
        fields,
        words: Vec::with_capacity(fields.argv.len()),
        outputs: BTreeSet::new(),
    };
    // rules_rust cargo/private/cargo_build_script.bzl:590–624,663–684.
    argv.read_path("", false, File)?;
    argv.read_path("--script=", false, File)?;
    argv.read_literal("--links=")?;
    let out = argv.read_path("--out_dir=", true, Directory)?;
    if out.id != fields.primary {
        return Err(argv.issue("--out_dir does not identify the primary output"));
    }
    for prefix in [
        "--env_out=",
        "--flags_out=",
        "--link_flags=",
        "--link_search_paths=",
        "--dep_env_out=",
    ] {
        argv.read_path(prefix, true, File)?;
    }
    argv.read_literal("--rundir=")?;
    if argv.has_prefix("--stdout=") {
        argv.read_path("--stdout=", true, File)?;
        argv.read_path("--stderr=", true, File)?;
    }
    while argv.has_prefix("--input_dep_env_path=") {
        argv.read_path("--input_dep_env_path=", false, File)?;
    }
    // _create_runfiles_dir (336–357) emits the directory, a literal retain
    // list, then one ordered `File.path=rlocationpath` row per retained input.
    let runfiles = argv.read_path("", true, Directory)?;
    argv.read_literal("")?;
    while let Some(word) = fields.argv.get(argv.words.len()) {
        let (path, location) = word
            .split_once('=')
            .filter(|(_, location)| !location.is_empty())
            .ok_or_else(|| argv.issue("unmodeled CargoBuildScriptRun runfiles row"))?;
        let found = artifact(fields.inputs, path, None)
            .ok_or_else(|| argv.issue("runfiles operand has no exact declared input"))?;
        argv.words
            .push(Word::PathWithSuffix("=", found.id, found.kind, location));
    }
    if argv.outputs.len() != fields.outputs.len() {
        return Err(argv.issue("unmodeled CargoBuildScriptRun output"));
    }
    Ok(Argv {
        words: argv.words,
        runfiles,
    })
}

#[derive(Clone, Copy)]
enum EnvironmentRole {
    Input(&'static str),
    RunfilesDirectory,
    RustFlags,
    Literal,
}

struct EnvironmentAdmission {
    roles: &'static [(&'static str, EnvironmentRole)],
    required: &'static [&'static str],
}

fn admission(owner: &str) -> Option<EnvironmentAdmission> {
    // This authored BUILD adds only the reviewed execpath binding. Other
    // cargo_build_script owners may override the defaults with opaque text.
    (owner == OWNER).then_some(EnvironmentAdmission {
        roles: &[
            ("CARGO", EnvironmentRole::Input("${pwd}/")),
            ("CARGO_ENCODED_RUSTFLAGS", EnvironmentRole::RustFlags),
            ("CARGO_MANIFEST_DIR", EnvironmentRole::RunfilesDirectory),
            ("DEBUG", EnvironmentRole::Literal),
            ("NUM_JOBS", EnvironmentRole::Literal),
            ("OPT_LEVEL", EnvironmentRole::Literal),
            ("PROFILE", EnvironmentRole::Literal),
            ("RUSTC", EnvironmentRole::Input("")),
            ("RUSTDOC", EnvironmentRole::Input("")),
            ("SLUG_BAZEL_PROTOC", EnvironmentRole::Input("${pwd}/")),
        ],
        required: &[
            "CARGO_ENCODED_RUSTFLAGS",
            "CARGO_MANIFEST_DIR",
            "RUSTC",
            "RUSTDOC",
            "SLUG_BAZEL_PROTOC",
        ],
    })
}

fn project_rust_flags<'a>(
    value: &'a str,
    fields: &DeclaredSpawnFields<'a>,
    configured_owner: &impl Fn(usize) -> Option<(usize, usize)>,
) -> Option<Word<'a>> {
    // rules_rust prepends this operand and joins the authored flags with a
    // literal escape. The runner decodes the separator only at execution.
    let payload = value.strip_prefix("--sysroot=${pwd}/")?;
    let (root, flags) = match payload.split_once(r"\x1f") {
        Some((root, flags)) => (root, Some(flags)),
        None => (payload, None),
    };
    if root
        .split('/')
        .any(|component| matches!(component, "" | "." | ".."))
    {
        return None;
    }
    // The sysroot marker establishes the directory in rules_rust, but the
    // action declares the tools within it. Bind both exact File inputs.
    let tool = |key, leaf| {
        let (_, path) = fields.fixed.iter().find(|(name, _)| name == key)?;
        let suffix = path.strip_prefix(root)?.strip_prefix("/bin/")?;
        if suffix != leaf {
            return None;
        }
        let id = artifact(fields.inputs, path, Some(FieldArtifactKind::File))?.id;
        let FieldArtifactId::Produced { action, .. } = id else {
            return None;
        };
        Some((id, configured_owner(action)?))
    };
    let (rustc, rustc_owner) = tool("RUSTC", "rustc")?;
    let (rustdoc, rustdoc_owner) = tool("RUSTDOC", "rustdoc")?;
    (rustc != rustdoc && rustc_owner == rustdoc_owner).then_some(Word::RustSysroot {
        tools: [rustc, rustdoc],
        flags,
    })
}

fn project_environment<'a>(
    fields: &DeclaredSpawnFields<'a>,
    runfiles: FieldArtifact<'a>,
    admission: &EnvironmentAdmission,
    configured_owner: &impl Fn(usize) -> Option<(usize, usize)>,
) -> Result<Vec<(&'a str, Word<'a>)>, FieldIssue> {
    let issue = |ordinal, reason| FieldIssue {
        section: "fixed_environment",
        ordinal,
        reason,
    };
    let mut keys = BTreeSet::new();
    let mut mapped = Vec::with_capacity(fields.fixed.len());
    for (ordinal, (key, value)) in fields.fixed.iter().enumerate() {
        if key.is_empty() || !keys.insert(key.as_str()) {
            return Err(issue(
                ordinal,
                "fixed environment has a missing or repeated key",
            ));
        }
        let role = admission
            .roles
            .iter()
            .find_map(|(field, role)| (*field == key.as_str()).then_some(*role));
        let value = match role {
            Some(EnvironmentRole::Input(prefix)) => {
                let found = value
                    .strip_prefix(prefix)
                    .and_then(|path| artifact(fields.inputs, path, Some(FieldArtifactKind::File)))
                    .ok_or_else(|| {
                        issue(
                            ordinal,
                            "typed environment operand has no exact declared File input",
                        )
                    })?;
                Word::Path(prefix, found.id)
            }
            Some(EnvironmentRole::RunfilesDirectory) => {
                let suffix = value
                    .strip_prefix(runfiles.path)
                    .and_then(|tail| tail.strip_prefix('/'))
                    .filter(|tail| !tail.is_empty())
                    .ok_or_else(|| {
                        issue(
                            ordinal,
                            "manifest directory is outside the declared runfiles output",
                        )
                    })?;
                Word::PathWithSuffix("/", runfiles.id, runfiles.kind, suffix)
            }
            Some(EnvironmentRole::RustFlags) => project_rust_flags(value, fields, configured_owner)
                .ok_or_else(|| issue(ordinal, "Rust sysroot lacks both exact configured tools"))?,
            Some(EnvironmentRole::Literal) => Word::Literal(value),
            None => Word::Opaque(value),
        };
        mapped.push((key.as_str(), value));
    }
    if admission.required.iter().any(|key| !keys.contains(key)) {
        return Err(issue(
            fields.fixed.len(),
            "required typed fixed environment key is absent",
        ));
    }
    Ok(mapped)
}

pub(super) fn compare_cargo_build_script_fields(
    owner: &str,
    left: &DeclaredSpawnFields<'_>,
    right: &DeclaredSpawnFields<'_>,
    configured_owner: impl Fn(usize) -> Option<(usize, usize)>,
) -> FieldComparison {
    let mut report = FieldComparison::default();
    let Some(admission) = admission(owner) else {
        report.unsupported(FieldIssue {
            section: "admission",
            ordinal: 0,
            reason: "CargoBuildScriptRun owner lacks checked environment provenance",
        });
        return report;
    };
    if validate_fields(left).is_none() || validate_fields(right).is_none() {
        report.unsupported(FieldIssue {
            section: "admission",
            ordinal: 0,
            reason: "invalid or oversized field comparison input",
        });
        return report;
    }
    let (left_argv, right_argv) =
        match project_argv(left).and_then(|lhs| project_argv(right).map(|rhs| (lhs, rhs))) {
            Ok(fields) => fields,
            Err(issue) => {
                report.unsupported(issue);
                return report;
            }
        };
    report.compare("argv", &left_argv.words, &right_argv.words);
    report.ordered_argv_equal = report.matched != 0 && report.differing == 0;
    let environment =
        |fields, runfiles| project_environment(fields, runfiles, &admission, &configured_owner);
    match environment(left, left_argv.runfiles)
        .and_then(|lhs| environment(right, right_argv.runfiles).map(|rhs| (lhs, rhs)))
    {
        Ok((lhs, rhs)) => report.compare_environment(&lhs, &rhs),
        Err(issue) => report.unsupported(issue),
    }
    report
}

#[cfg(test)]
mod tests {
    use FieldArtifactKind::Directory;
    use FieldArtifactKind::File;

    use super::*;

    struct Fixture {
        root: &'static str,
        argv: Vec<String>,
        fixed: Vec<(String, String)>,
    }

    impl Fixture {
        fn new(root: &'static str) -> Self {
            let argv = vec![
                format!("{root}/runner"),
                format!("--script={root}/script"),
                "--links=literal=bazel-out/k8-fastbuild/bin/runner".into(),
                format!("--out_dir={root}/script.out_dir"),
                format!("--env_out={root}/script.env"),
                format!("--flags_out={root}/script.flags"),
                format!("--link_flags={root}/script.linkflags"),
                format!("--link_search_paths={root}/script.linksearchpaths"),
                format!("--dep_env_out={root}/script.depenv"),
                "--rundir=".into(),
                format!("--input_dep_env_path={root}/dep.env"),
                format!("{root}/script.cargo_runfiles"),
                ".proto,.rs".into(),
                "pkg/message.proto=_main/pkg/message.proto".into(),
                format!("{root}/protoc=_main/bin/protoc"),
            ];
            let fixed = [
                ("CARGO", format!("\u{24}{{pwd}}/{root}/cargo")),
                (
                    "CARGO_MANIFEST_DIR",
                    format!("{root}/script.cargo_runfiles/_main/pkg"),
                ),
                ("NUM_JOBS", "1".into()),
                ("RUSTC", format!("{root}/toolchain/bin/rustc")),
                ("RUSTDOC", format!("{root}/toolchain/bin/rustdoc")),
                (
                    "CARGO_ENCODED_RUSTFLAGS",
                    format!("--sysroot=${{pwd}}/{root}/toolchain"),
                ),
                ("SLUG_BAZEL_PROTOC", format!("${{pwd}}/{root}/protoc")),
            ]
            .map(|(key, value)| (key.into(), value))
            .into();
            Self { root, argv, fixed }
        }

        fn with_fields<T>(&self, compare: impl FnOnce(&mut DeclaredSpawnFields<'_>) -> T) -> T {
            let produced = |action, output| FieldArtifactId::Produced { action, output };
            let input_paths = [
                "cargo",
                "dep.env",
                "protoc",
                "runner",
                "toolchain/bin/rustc",
                "toolchain/bin/rustdoc",
                "script",
            ]
            .map(|name| format!("{}/{name}", self.root));
            let mut inputs: Vec<_> = input_paths
                .iter()
                .enumerate()
                .map(|(i, path)| FieldArtifact {
                    path,
                    id: produced(i + 1, 0),
                    kind: File,
                })
                .collect();
            inputs.push(FieldArtifact {
                path: "pkg/message.proto",
                id: FieldArtifactId::Source("pkg/message.proto"),
                kind: File,
            });
            inputs.sort_unstable_by_key(|row| row.path);
            let output_paths = [
                "cargo_runfiles",
                "depenv",
                "env",
                "flags",
                "linkflags",
                "linksearchpaths",
                "out_dir",
            ]
            .map(|suffix| format!("{}/script.{suffix}", self.root));
            let outputs = output_paths.each_ref().map(|path| FieldArtifact {
                path,
                id: produced(0, 0),
                kind: File,
            });
            let mut outputs = outputs;
            for (i, output) in outputs.iter_mut().enumerate() {
                output.id = produced(0, i);
                if matches!(i, 0 | 6) {
                    output.kind = Directory;
                }
            }
            compare(&mut DeclaredSpawnFields {
                argv: &self.argv,
                fixed: &self.fixed,
                inputs: &inputs,
                outputs: &outputs,
                primary: produced(0, 6),
            })
        }
    }

    fn compare(left: &Fixture, right: &Fixture) -> FieldComparison {
        left.with_fields(|left| {
            right.with_fields(|right| {
                compare_cargo_build_script_fields(OWNER, left, right, tool_owner)
            })
        })
    }

    fn tool_owner(action: usize) -> Option<(usize, usize)> {
        matches!(action, 5 | 6).then_some((1, 1))
    }

    #[test]
    fn cargo_build_script_fields_match_a_configured_root_change_only_at_typed_slots() {
        let left = Fixture::new("bazel-out/k8-fastbuild/bin/pkg");
        let mut right = Fixture::new("bazel-out/slug-config/bin/pkg");
        assert_eq!(
            compare(&left, &right),
            FieldComparison {
                ordered_argv_equal: true,
                matched: left.argv.len() + left.fixed.len(),
                ..Default::default()
            }
        );
        right.argv[2].push_str(".changed");
        assert_eq!(compare(&left, &right).differing, 1);
        right.argv[2] = left.argv[2].clone();
        right.argv.swap(13, 14);
        assert_eq!(compare(&left, &right).differing, 2);
        right.argv.swap(13, 14);
        right.fixed.swap(3, 4);
        assert_eq!(compare(&left, &right).differing, 2);
    }

    #[test]
    fn cargo_build_script_fields_require_exact_artifact_coordinates_and_known_grammar() {
        let left = Fixture::new("bazel-out/k8-fastbuild/bin/pkg");
        let mut right = Fixture::new("bazel-out/slug-config/bin/pkg");
        let changed = left.with_fields(|left| {
            right.with_fields(|right| {
                let mut inputs = right.inputs.to_vec();
                inputs
                    .iter_mut()
                    .find(|row| row.path.ends_with("/protoc"))
                    .unwrap()
                    .id = FieldArtifactId::Produced {
                    action: 25,
                    output: 0,
                };
                let altered = DeclaredSpawnFields {
                    inputs: &inputs,
                    ..*right
                };
                compare_cargo_build_script_fields(OWNER, left, &altered, tool_owner)
            })
        });
        assert_eq!(changed.differing, 2);
        right
            .argv
            .insert(10, format!("--unknown={}/runner", right.root));
        let unsupported = compare(&left, &right);
        assert_eq!(unsupported.unsupported, 1);
        assert_eq!(unsupported.first_issue.unwrap().ordinal, 10);
    }

    #[test]
    fn cargo_build_script_fields_require_the_authored_protoc_execroot_prefix() {
        let left = Fixture::new("bazel-out/k8-fastbuild/bin/pkg");
        let mut right = Fixture::new("bazel-out/slug-config/bin/pkg");
        let ordinal = right.fixed.len() - 1;
        for invalid in [
            format!("{}/protoc", right.root),
            format!("${{pwd}}/{}/protoc-copy", right.root),
        ] {
            right.fixed[ordinal].1 = invalid;
            let refusal = compare(&left, &right);
            assert_eq!(refusal.unsupported, 1);
            assert_eq!(
                refusal.first_issue,
                Some(FieldIssue {
                    section: "fixed_environment",
                    ordinal,
                    reason: "typed environment operand has no exact declared File input",
                })
            );
        }
    }

    #[test]
    fn cargo_build_script_fields_refuse_unknown_environment_provenance() {
        let mut left = Fixture::new("bazel-out/k8-fastbuild/bin/pkg");
        let mut right = Fixture::new("bazel-out/slug-config/bin/pkg");
        left.fixed.push((
            "UNKNOWN_FLAGS".into(),
            format!("--sysroot={}/toolchain", left.root),
        ));
        right.fixed.push((
            "UNKNOWN_FLAGS".into(),
            format!("--sysroot={}/toolchain", right.root),
        ));
        assert_eq!(compare(&left, &right).unsupported, 1);
        left.with_fields(|left| {
            right.with_fields(|right| {
                let unknown = compare_cargo_build_script_fields(
                    "@@//other:build_script",
                    left,
                    right,
                    tool_owner,
                );
                assert_eq!(unknown.matched, 0);
                assert_eq!(unknown.unsupported, 1);
            })
        });
    }

    #[test]
    fn encoded_rustflags_bind_exact_sysroot_tools_and_keep_authored_bytes() {
        let mut left = Fixture::new("bazel-out/k8-fastbuild/bin/pkg");
        let mut right = Fixture::new("bazel-out/slug-config/bin/pkg");
        let ordinal = 5;
        let tail = r"\x1f-Copt-level=2\x1f--sysroot=literal\x1f";
        left.fixed[ordinal].1.push_str(tail);
        right.fixed[ordinal].1.push_str(tail);
        assert_eq!(
            compare(&left, &right).matched,
            left.argv.len() + left.fixed.len()
        );
        let flags = &mut right.fixed[ordinal].1;
        flags.truncate(flags.len() - 4);
        assert_eq!(compare(&left, &right).differing, 1);
        right.fixed[ordinal].1 = format!("--sysroot=${{pwd}}/{}/toolchain/bin", right.root);
        assert_eq!(compare(&left, &right).unsupported, 1);
        right.fixed[ordinal].1 = format!("--sysroot=${{pwd}}/{}/toolchain", right.root);
        left.with_fields(|left| {
            right.with_fields(|right| {
                let unknown = compare_cargo_build_script_fields(OWNER, left, right, |action| {
                    Some((action, 1))
                });
                assert_eq!(unknown.unsupported, 1);
                assert_eq!(unknown.first_issue.unwrap().ordinal, ordinal);
            })
        });
    }
}

// Bounded command-family comparison, independent from optional full recipe receipts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum CommandFamily { Cargo, Cpp }
impl CommandFamily {
    pub(super) fn read(name: &str) -> Option<Self> {
        match name { FAMILY => Some(Self::Cargo), "CppCompile" => Some(Self::Cpp), _ => None }
    }
    fn index(self) -> usize { match self { Self::Cargo => 0, Self::Cpp => 1 } }
}

const FAMILY_REFUSAL: &str = "family_command_capture_unavailable";
const CARGO_RUNNER: &str = "@@rules_rust+//cargo/private/cargo_build_script_runner:runner";

struct CommandFingerprint {
    words: usize,
    raw: [u8;32],
    normalized: Option<ProjectionFingerprint>,
    cpp_issue: Option<CppIssue>,
    cpp_words: Option<Box<[CppWordFingerprint]>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct ProjectionFingerprint {
    digest: [u8;32],
    complete: bool,
}

fn raw_fingerprint(words: impl ExactSizeIterator<Item = impl AsRef<str>>) -> Result<CommandFingerprint, &'static str> {
    use sha2::{Digest, Sha256};
    let count = words.len();
    if count == 0 || count > MAX_FIELDS { return Err(FAMILY_REFUSAL); }
    let mut debit = ProjectionBudget::default();
    let mut hash = Sha256::new();
    hash.update(b"slug.stage103.family-logical-argv\0v1");
    hash.update((count as u32).to_be_bytes());
    for word in words {
        let word = word.as_ref();
        debit.charge(word.len() + 4).ok_or(FAMILY_REFUSAL)?;
        if word.contains('\0') { return Err(FAMILY_REFUSAL); }
        hash.update((word.len() as u32).to_be_bytes());
        hash.update(word.as_bytes());
    }
    Ok(CommandFingerprint { words: count, raw: hash.finalize().into(), normalized: None, cpp_issue: None, cpp_words: None })
}

fn write_role(hash: &mut sha2::Sha256, affix: &str, id: FieldArtifactId<'_>, kind: Option<FieldArtifactKind>, suffix: &str) {
    use sha2::Digest;
    hash.update([1]);
    hash.update((affix.len() as u32).to_be_bytes());
    hash.update(affix.as_bytes());
    match id {
        FieldArtifactId::Produced { action, output } => {
            hash.update([0]);
            hash.update((action as u32).to_be_bytes());
            hash.update((output as u32).to_be_bytes());
        }
        FieldArtifactId::Source(path) => {
            hash.update([1]);
            hash.update((path.len() as u32).to_be_bytes());
            hash.update(path.as_bytes());
        }
    }
    hash.update([match kind { None => 0, Some(FieldArtifactKind::File) => 1, Some(FieldArtifactKind::Directory) => 2, Some(FieldArtifactKind::Other) => 3 }]);
    hash.update((suffix.len() as u32).to_be_bytes());
    hash.update(suffix.as_bytes());
}
fn write_raw_word(hash: &mut sha2::Sha256, word: &str) {
    use sha2::Digest;
    hash.update([0]);
    hash.update((word.len() as u32).to_be_bytes());
    hash.update(word.as_bytes());
}

fn cargo_normalized(fields: &DeclaredSpawnFields<'_>, runner: &impl Fn(usize) -> bool) -> Option<ProjectionFingerprint> {
    use sha2::{Digest, Sha256};
    let argv = project_argv(fields).ok()?;
    let Some(Word::Path("", FieldArtifactId::Produced { action, .. })) = argv.words.first() else { return None };
    if !runner(*action) { return None; }
    let mut hash = Sha256::new();
    hash.update(b"slug.stage103.cargo-logical-roles\0v1");
    hash.update((argv.words.len() as u32).to_be_bytes());
    for word in argv.words {
        match word {
            Word::Literal(word) => write_raw_word(&mut hash, word),
            Word::Path(affix,id) => write_role(&mut hash,affix,id,None,""),
            Word::PathWithSuffix(affix,id,kind,suffix) => write_role(&mut hash,affix,id,Some(kind),suffix),
            _ => return None,
        }
    }
    Some(ProjectionFingerprint { digest: hash.finalize().into(), complete: true })
}

// The C++ comparator authenticates the actual emitted words. Slug's optional
// observation comes from the same feature expansion; Bazel's pinned native
// CppCompile command grammar still requires exact declared artifact membership.
use crate::runtime::aquery_receipt::CppWordOrigin;

#[derive(Clone, Copy)]
struct CppIssue {
    code: &'static str,
    word: Option<usize>,
    role: &'static str,
}
impl CppIssue {
    fn new(code: &'static str, word: Option<usize>, role: &'static str) -> Self { Self { code, word, role } }
    fn json(self) -> serde_json::Value { serde_json::json!([self.code,self.word,self.role]) }
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct CppWordFingerprint {
    role: &'static str,
    proved: bool,
    sha256: [u8;32],
}
impl CppWordFingerprint {
    fn json(self) -> serde_json::Value { serde_json::json!([self.role,self.proved,hex::encode(self.sha256)]) }
}

struct CppProjection {
    fingerprint: ProjectionFingerprint,
    issue: Option<CppIssue>,
    words: Option<Box<[CppWordFingerprint]>>,
}

fn cpp_trace_bytes(words: usize) -> Option<usize> {
    // The existing family field cap bounds both retained Bazel word evidence
    // and its single matching Slug trial, including that trial's origin bytes.
    // Eight origin bytes per attributed word conservatively covers Vec's
    // initial and geometric capacity for the single current action.
    words.checked_mul(2 * std::mem::size_of::<CppWordFingerprint>() + 8 * std::mem::size_of::<CppWordOrigin>())
}

fn cpp_project(fields: &DeclaredSpawnFields<'_>, typed: Option<[&str;3]>, origins: Option<&[CppWordOrigin]>, trace: bool) -> Result<CppProjection,CppIssue> {
    use sha2::{Digest, Sha256};
    let issue=|code,word,role| CppIssue::new(code,word,role);
    if fields.outputs.len()!=2 || fields.outputs.iter().any(|row| row.kind!=FieldArtifactKind::File) {
        return Err(issue("output_roster",None,"command"));
    }
    if origins.is_some_and(|origins| origins.len().checked_add(1)!=Some(fields.argv.len())) {
        return Err(issue("origin_roster",None,"command"));
    }
    let origin_matches=|position:usize, expected:CppWordOrigin| origins.is_none_or(|origins|
        position.checked_sub(1).and_then(|index| origins.get(index))==Some(&expected));
    let mut positions = [None; 3];
    for (role, (flag, name, origin)) in [
        ("-c","source",CppWordOrigin::Source), ("-o","object",CppWordOrigin::Object),
        ("-MF","dotd",CppWordOrigin::Dotd),
    ].into_iter().enumerate() {
        let mut found = fields.argv.iter().enumerate().filter(|(_, word)| word.as_str()==flag);
        let (index,_) = found.next().ok_or(issue("role_flag_absent",None,name))?;
        if let Some((duplicate,_))=found.next() {return Err(issue("role_flag_repeated",Some(duplicate),name));}
        let position=index+1;
        let path = fields.argv.get(position).ok_or(issue("role_operand_absent",Some(index),name))?;
        if typed.is_some_and(|paths| paths[role]!=path.as_str()) { return Err(issue("typed_artifact_differs",Some(position),name)); }
        if !origin_matches(position,origin) || !origin_matches(index,CppWordOrigin::Literal) {
            return Err(issue("expansion_origin_unproved",Some(position),name));
        }
        let artifact = artifact(if role==0 { fields.inputs } else { fields.outputs },path,Some(FieldArtifactKind::File))
            .ok_or(issue("declared_artifact_unavailable",Some(position),name))?;
        if role==1 && artifact.id!=fields.primary || role==2 && artifact.id==fields.primary { return Err(issue("output_role_differs",Some(position),name)); }
        positions[role]=Some((position,artifact.id));
    }
    let [Some((source_at,source)),Some((object_at,object)),Some((dotd_at,dotd))]=positions else { return Err(issue("role_roster",None,"command")); };
    if source_at==object_at || source_at==dotd_at || object_at==dotd_at || object==dotd { return Err(issue("role_roster",None,"command")); }
    let mut seeds = fields.argv.iter().enumerate().filter(|(_,word)|word.starts_with("-frandom-seed="));
    let seed = if let Some((position,word))=seeds.next() {
        if word.strip_prefix("-frandom-seed=")!=Some(fields.argv[object_at].as_str()) || seeds.next().is_some() { return Err(issue("output_role_differs",Some(position),"seed")); }
        if !origin_matches(position,CppWordOrigin::Seed) { return Err(issue("expansion_origin_unproved",Some(position),"seed")); }
        Some(position)
    } else { None };
    let mut hash=Sha256::new();
    hash.update(b"slug.stage103.cpp-effective-command-roles\0v1");
    hash.update((fields.argv.len() as u32).to_be_bytes());
    let mut words=if trace {
        let mut words=Vec::new();
        if words.try_reserve_exact(fields.argv.len()).is_ok() && words.capacity()==fields.argv.len() { Some(words) } else { None }
    } else { None };
    let mut first_unproved=None;
    for (position,word) in fields.argv.iter().enumerate() {
        let exact = if position==source_at { Some(("source","-c",source,FieldArtifactKind::File)) }
            else if position==object_at { Some(("object","-o",object,FieldArtifactKind::File)) }
            else if position==dotd_at { Some(("dotd","-MF",dotd,FieldArtifactKind::File)) }
            else if Some(position)==seed { Some(("seed","-frandom-seed=",object,FieldArtifactKind::File)) }
            else { None };
        let mut word_hash=words.as_ref().map(|_| {
            let mut hash=Sha256::new();
            hash.update(b"slug.stage103.cpp-effective-word\0v1");
            hash
        });
        let (role,proved) = if let Some((role,affix,id,kind))=exact {
            write_role(&mut hash,affix,id,Some(kind),"");
            if let Some(word_hash)=word_hash.as_mut(){write_role(word_hash,affix,id,Some(kind),"");}
            (role,true)
        } else {
            let previous=position.checked_sub(1).and_then(|index|fields.argv.get(index)).map(String::as_str);
            // These flag shapes are the pinned legacy feature grammar. A
            // differing directory is normalized only when it is itself an
            // exact declared TreeArtifact, never from a File path prefix.
            let directory = if let Some(path)=word.strip_prefix("--sysroot=").filter(|p|!p.is_empty()) {Some(("sysroot","--sysroot=",path,CppWordOrigin::Sysroot,FieldArtifactKind::Directory,false))}
                else if let Some(path)=word.strip_prefix("-I").filter(|p|!p.is_empty()) {Some(("include","-I",path,CppWordOrigin::Include,FieldArtifactKind::Directory,false))}
                else if let Some(path)=word.strip_prefix("-F").filter(|p|!p.is_empty()) {Some(("framework_include","-F",path,CppWordOrigin::FrameworkInclude,FieldArtifactKind::Directory,false))}
                else if let Some(path)=word.strip_prefix("-B").filter(|p|!p.is_empty()) {Some(("toolchain_directory","-B",path,CppWordOrigin::ToolchainDirectory,FieldArtifactKind::Directory,false))}
                else { match previous {
                    Some("-iquote")=>Some(("quote_include","-iquote",word.as_str(),CppWordOrigin::QuoteInclude,FieldArtifactKind::Directory,true)),
                    Some("-isystem")=>Some(("system_include","-isystem",word.as_str(),CppWordOrigin::SystemInclude,FieldArtifactKind::Directory,true)),
                    Some("-include")=>Some(("forced_include","-include",word.as_str(),CppWordOrigin::ForcedInclude,FieldArtifactKind::File,true)),
                    _=>None,
                }};
            let (role, normalized, refusal)=if position==0 {
                ("compiler",artifact(fields.inputs,word,Some(FieldArtifactKind::File)).map(|file|("compiler",file.id,file.kind)),"declared_artifact_unavailable")
            } else if let Some((role,affix,path,expected,kind,split))=directory {
                let origin=origin_matches(position,expected) && (!split || origin_matches(position-1,CppWordOrigin::Literal));
                (role,origin.then(||artifact(fields.inputs,path,Some(kind))).flatten().map(|file|(affix,file.id,file.kind)),
                    if origin {"declared_artifact_unavailable"} else {"expansion_origin_unproved"})
            } else {("literal",None,"unmodeled_word")};
            if let Some((affix,id,kind))=normalized {
                write_role(&mut hash,affix,id,Some(kind),"");
                if let Some(word_hash)=word_hash.as_mut(){write_role(word_hash,affix,id,Some(kind),"");}
                (role,true)
            } else {
                let control=role=="literal" && matches!(word.as_str(),"-c"|"-o"|"-MF"|"-MD"|"-fPIC"|"-iquote"|"-isystem"|"-include")
                    && origin_matches(position,CppWordOrigin::Literal);
                if !control { first_unproved.get_or_insert(issue(refusal,Some(position),role)); }
                write_raw_word(&mut hash,word);
                if let Some(word_hash)=word_hash.as_mut(){write_raw_word(word_hash,word);}
                (role,control)
            }
        };
        if let (Some(words),Some(word_hash))=(words.as_mut(),word_hash) { words.push(CppWordFingerprint {role,proved,sha256:word_hash.finalize().into()}); }
    }
    Ok(CppProjection {
        fingerprint:ProjectionFingerprint {digest:hash.finalize().into(),complete:first_unproved.is_none()},
        issue:first_unproved,words:words.map(Vec::into_boxed_slice),
    })
}

fn cpp_fingerprint(fields:&CapturedSpawnFields, inverse:Option<&[usize]>, typed:Option<[&str;3]>, origins:Option<&[CppWordOrigin]>, trace:bool) -> Result<CppProjection,CppIssue> {
    fields.with_fields(inverse,|fields| {
        validate_fields(fields).ok_or(CppIssue::new("field_schema",None,"command"))?;
        cpp_project(fields,typed,origins,trace)
    }).map_err(|_|CppIssue::new("producer_coordinates",None,"command"))?
}

fn cargo_fingerprint(fields: &CapturedSpawnFields, inverse: Option<&[usize]>, runner: &impl Fn(usize)->bool) -> Option<ProjectionFingerprint> {
    fields.with_fields(inverse, |fields| { validate_fields(fields)?; cargo_normalized(fields,runner) }).ok().flatten()
}

#[cfg(test)]
fn cpp_normalized(fields:&DeclaredSpawnFields<'_>,typed:Option<[&str;3]>) -> Option<ProjectionFingerprint> {
    cpp_project(fields,typed,None,false).ok().map(|projection|projection.fingerprint)
}

impl CommandFingerprint {
    fn cpp(mut self, result:Result<CppProjection,CppIssue>) -> Self {
        match result {
            Ok(projection)=>{self.normalized=Some(projection.fingerprint);self.cpp_issue=projection.issue;self.cpp_words=projection.words;}
            Err(issue)=>self.cpp_issue=Some(issue),
        }
        self
    }
}

pub(super) struct RawFamilyCommand {
    family: CommandFamily,
    rule: String,
    configuration: String,
    key: String,
    discovers: bool,
    pub(super) argv: Vec<serde_json::Value>,
}

pub(super) struct BazelFamilyCommands {
    rows: std::collections::BTreeMap<u32,RawFamilyCommand>,
    fingerprints: std::collections::BTreeMap<usize, (CommandFamily, Result<CommandFingerprint,&'static str>)>,
    cpp_trace_left: usize,
    roster: [usize;2],
    graph_sha256: [u8;32],
    evidence: [u8;32],
    invalid: bool,
}

impl BazelFamilyCommands {
    pub(super) fn read(bytes: &[u8], graph_sha256: &str) -> Result<Self,&'static str> {
        use sha2::{Digest,Sha256};
        if bytes.is_empty() || bytes.len()>MAX_FIELD_BYTES { return Err(FAMILY_REFUSAL); }
        let raw:serde_json::Value=serde_json::from_slice(bytes).map_err(|_|FAMILY_REFUSAL)?;
        let digest=|v:&serde_json::Value| -> Result<String,&'static str> {
            v.as_str().filter(|s|s.len()==64&&s.bytes().all(|b| b.is_ascii_digit()||(b'a'..=b'f').contains(&b))).map(str::to_owned).ok_or(FAMILY_REFUSAL)
        };
        if serde_json::to_vec(&raw).map_err(|_|FAMILY_REFUSAL)?!=bytes || raw.as_object().is_none_or(|row|row.len()!=6)
            || raw["version"].as_u64()!=Some(1) || raw["scope"].as_str()!=Some("bazel_family_logical_argv")
            || digest(&raw["release_graph_sha256"])?!=graph_sha256 { return Err(FAMILY_REFUSAL); }
        digest(&raw["selected_aquery_sha256"])?;
        let graph_sha256=hex::decode(graph_sha256).ok().and_then(|bytes|bytes.try_into().ok()).ok_or(FAMILY_REFUSAL)?;
        let mut roster=[0usize;2];
        if raw["roster"].as_object().is_none_or(|row|row.len()!=2) { return Err(FAMILY_REFUSAL); }
        for (index,name) in [FAMILY,"CppCompile"].into_iter().enumerate() {
            roster[index]=raw["roster"][name].as_u64().and_then(|n|usize::try_from(n).ok()).filter(|&n|(1..=8192).contains(&n)).ok_or(FAMILY_REFUSAL)?;
        }
        let total=roster.iter().sum::<usize>();
        if total>8192 { return Err(FAMILY_REFUSAL); }
        let mut rows=std::collections::BTreeMap::new();
        let mut counts=[0;2];
        let mut prior=0;
        let mut raw=raw;
        let values=raw["actions"].as_array_mut().filter(|rows|rows.len()==total).ok_or(FAMILY_REFUSAL)?;
        for value in values {
            if value.as_object().is_none_or(|row|row.len()!=7) { return Err(FAMILY_REFUSAL); }
            let primary=value["primary_artifact"].as_u64().and_then(|n|u32::try_from(n).ok()).filter(|&n|n>prior).ok_or(FAMILY_REFUSAL)?;
            prior=primary;
            let family=value["family"].as_str().and_then(CommandFamily::read).ok_or(FAMILY_REFUSAL)?;
            counts[family.index()]+=1;
            let rule=value["rule_class"].as_str().filter(|s|!s.is_empty()&&s.len()<=128&&s.is_ascii()).ok_or(FAMILY_REFUSAL)?.to_owned();
            let configuration=digest(&value["configuration_checksum"])?;
            let key=digest(&value["action_key"])?;
            let discovers=value["discovers_inputs"].as_bool().ok_or(FAMILY_REFUSAL)?;
            let argv=std::mem::take(&mut value["argv"]).as_array_mut().map(std::mem::take).filter(|row|row.len()<=MAX_FIELDS).ok_or(FAMILY_REFUSAL)?;
            if argv.iter().any(|word|word.as_str().is_none_or(|word|word.contains('\0'))) { return Err(FAMILY_REFUSAL); }
            rows.insert(primary,RawFamilyCommand{family,rule,configuration,key,discovers,argv});
        }
        if counts!=roster { return Err(FAMILY_REFUSAL); }
        Ok(Self { rows,fingerprints:Default::default(),cpp_trace_left:MAX_FIELD_BYTES - bytes.len(),roster,graph_sha256,evidence:Sha256::digest(bytes).into(),invalid:false })
    }
    pub(super) fn refuse(&mut self) { self.invalid=true; }
    pub(super) fn take(&mut self, primary:u32, family:CommandFamily, key:&str, configuration:&str, rule:&str, discovers:bool) -> Option<RawFamilyCommand> {
        let row=self.rows.remove(&primary);
        if row.as_ref().is_none_or(|row| row.family!=family || row.key!=key || row.configuration!=configuration || row.rule!=rule || row.discovers!=discovers) { self.invalid=true; return None; }
        row
    }
    pub(super) fn record(&mut self, ordinal:usize, row:RawFamilyCommand, fields:Result<CapturedSpawnFields,String>, runner:&impl Fn(usize)->bool) {
        let fingerprint=(|| {
            let mut raw=raw_fingerprint(row.argv.iter().map(|word|word.as_str().expect("validated words")))?;
            if row.family==CommandFamily::Cargo {
                if row.rule=="cargo_build_script" && let Ok(fields)=fields { raw.normalized=cargo_fingerprint(&fields,None,runner); }
                return Ok(raw);
            }
            let issue=|code|CppIssue::new(code,None,"command");
            if !matches!(row.rule.as_str(),"cc_library"|"cc_binary"|"cc_test") {return Ok(raw.cpp(Err(issue("bazel_rule_class"))));}
            if !row.discovers {return Ok(raw.cpp(Err(issue("bazel_discovery"))));}
            let quote=cpp_trace_bytes(raw.words).filter(|&bytes|bytes<=self.cpp_trace_left);
            let proof=fields.map_err(|error|issue(match error.as_str() {
                "Bazel cache-leaf field count exceeds its bound"=>"bazel_field_count",
                "Bazel cache-leaf field byte bound"=>"bazel_field_bytes",
                "Bazel cache-leaf path work bound"=>"bazel_field_work",
                "Bazel cache-leaf field references an unsupported artifact kind"=>"bazel_artifact_kind",
                "Bazel cache-leaf action lacks its primary artifact"|"Bazel cache-leaf primary artifact is owned by another action"=>"bazel_primary_artifact",
                _=>"bazel_fields",
            })).and_then(|fields|cpp_fingerprint(&fields,None,None,None,quote.is_some()));
            if proof.as_ref().is_ok_and(|projection|projection.words.is_some()) {
                self.cpp_trace_left-=quote.expect("paid C++ word trace");
            }
            Ok(raw.cpp(proof))
        })();
        if self.fingerprints.insert(ordinal,(row.family,fingerprint)).is_some() { self.invalid=true; }
    }
}

use super::edges::{EdgeGraph, InputRef};
use super::inventory::OutputPath;
use crate::runtime::aquery_receipt::FamilyCommandObserver;
use slug_analysis_v2::{ConfiguredAction, ConfiguredCppCompileActionView};
use slug_build_api_v2::{ActionOutput, ActionOutputKind, AnalysisArtifact};

#[derive(Default)]
struct FamilyTotals {
    roster: usize,
    raw: usize,
    projection_equal: usize,
    normalized: usize,
    open: usize,
    first_open: Option<([usize;2], &'static str)>,
    cpp_first_open_detail: Option<serde_json::Value>,
}

// Raw equality is independent evidence. It never closes an unproved role.
fn compare_family_words(totals:&mut FamilyTotals, expected:&Result<CommandFingerprint,&'static str>, actual:&Result<CommandFingerprint,&'static str>) -> Option<&'static str> {
    match (expected,actual) {
        (Ok(a),Ok(b)) => {
            if a.words==b.words && a.raw==b.raw { totals.raw+=1; }
            if let (Some(left),Some(right))=(a.normalized,b.normalized)
                && a.words==b.words && left.digest==right.digest {
                totals.projection_equal+=1;
                if left.complete && right.complete { totals.normalized+=1;return None; }
                return Some("command_roles_incomplete");
            }
            Some("command_words_differ_or_unmodeled")
        }
        (Err(reason),_)|(_,Err(reason)) => Some(*reason),
    }
}

fn cpp_open_detail(pair:[usize;2], left:&Result<CommandFingerprint,&'static str>, right:&Result<CommandFingerprint,&'static str>) -> serde_json::Value {
    fn side<'a>(value:&'a Result<CommandFingerprint,&'static str>) -> Option<&'a CommandFingerprint> { value.as_ref().ok() }
    let counts=[side(left).map(|word|word.words),side(right).map(|word|word.words)];
    let hashes=[side(left).map(|word|hex::encode(word.raw)),side(right).map(|word|hex::encode(word.raw))];
    let authority=[left,right].map(|side| match side {
        Ok(value)=>value.cpp_issue.map(CppIssue::json),
        Err(_)=>Some(CppIssue::new("raw_capture",None,"command").json()),
    });
    let traces=side(left).and_then(|word|word.cpp_words.as_deref()).zip(side(right).and_then(|word|word.cpp_words.as_deref()));
    let difference=traces.and_then(|(a,b)| (0..a.len().max(b.len())).find(|&i|a.get(i)!=b.get(i)).map(|index| {
        serde_json::json!([index,a.get(index).copied().map(CppWordFingerprint::json),b.get(index).copied().map(CppWordFingerprint::json)])
    }));
    let proved=traces.map(|(a,b)|a.iter().zip(b).filter(|(a,b)|a.proved&&b.proved&&a==b).count());
    serde_json::json!({"pair":pair,"word_counts":counts,"raw_sha256":hashes,"authority":authority,
        "word_difference":difference,"same_proved_words":proved,"trace_complete":traces.is_some()})
}

pub(super) struct FamilyComparison<'a> {
    pending: std::collections::BTreeMap<usize,(usize,CommandFamily,Result<CommandFingerprint,&'static str>)>,
    totals: [FamilyTotals;2],
    bazel: &'a EdgeGraph,
    slug: &'a EdgeGraph,
    inverse: Vec<usize>,
    graph_sha256: [u8;32],
    evidence: [u8;32],
    invalid: bool,
    work: usize,
}
impl<'a> FamilyComparison<'a> {
    pub(super) fn new(mut capture:BazelFamilyCommands,bazel:&'a EdgeGraph,slug:&'a EdgeGraph,counterparts:&[usize]) -> Result<Self,&'static str> {
        if capture.invalid || !capture.rows.is_empty() || capture.fingerprints.len()!=capture.roster.iter().sum::<usize>()
            || bazel.actions.len()!=slug.actions.len() || counterparts.len()!=bazel.actions.len() || counterparts.len()>8192 { return Err(FAMILY_REFUSAL); }
        let mut inverse=vec![usize::MAX;slug.actions.len()];
        for (left,&right) in counterparts.iter().enumerate() {
            let slot=inverse.get_mut(right).ok_or(FAMILY_REFUSAL)?;
            if *slot!=usize::MAX || CommandFamily::read(&bazel.actions[left].family)!=CommandFamily::read(&slug.actions[right].family) { return Err(FAMILY_REFUSAL); }
            *slot=left;
        }
        let mut pending=std::collections::BTreeMap::new();
        let mut totals=[FamilyTotals::default(),FamilyTotals::default()];
        for (left,&right) in counterparts.iter().enumerate().filter(|(left,_)| CommandFamily::read(&bazel.actions[*left].family).is_some()) {
            let family=CommandFamily::read(&bazel.actions[left].family).ok_or(FAMILY_REFUSAL)?;
            totals[family.index()].roster+=1;
            let (_,fingerprint)=capture.fingerprints.remove(&left).filter(|(f,_)|*f==family).ok_or(FAMILY_REFUSAL)?;
            pending.insert(right,(left,family,fingerprint));
        }
        if [totals[0].roster,totals[1].roster]!=capture.roster || !capture.fingerprints.is_empty() { return Err(FAMILY_REFUSAL); }
        Ok(Self {pending,totals,bazel,slug,inverse,graph_sha256:capture.graph_sha256,evidence:capture.evidence,invalid:false,work:super::edges::MAX_INPUT_WORK})
    }
    fn runner(&self, ordinal:usize)->bool {
        self.bazel.actions.get(ordinal).is_some_and(|row| row.owner==CARGO_RUNNER&&row.family=="Rustc"&&row.role==super::inventory::ConfigurationRole::Exec)
    }
    fn record(&mut self,ordinal:usize,family:CommandFamily,actual:Result<CommandFingerprint,&'static str>) {
        let Some((left,expected_family,expected))=self.pending.remove(&ordinal) else { self.invalid=true; return; };
        if family!=expected_family { self.invalid=true; return; }
        let totals=&mut self.totals[family.index()];
        let reason=compare_family_words(totals,&expected,&actual);
        if let Some(reason)=reason {
            totals.open+=1;
            if totals.first_open.is_none() && family==CommandFamily::Cpp {
                totals.cpp_first_open_detail=Some(cpp_open_detail([left,ordinal],&expected,&actual));
            }
            totals.first_open.get_or_insert(([left,ordinal],reason));
        }
    }
    pub(super) fn finish(mut self) -> serde_json::Value {
        if self.invalid {return serde_json::json!({"matched":false,"reason":"family_command_roster"});}
        for (right,(left,family,expected)) in self.pending {
            let totals=&mut self.totals[family.index()];
            totals.open+=1;
            if totals.first_open.is_none() && family==CommandFamily::Cpp {
                totals.cpp_first_open_detail=Some(cpp_open_detail([left,right],&expected,&Err("family_command_not_rendered")));
            }
            totals.first_open.get_or_insert(([left,right],"family_command_not_rendered"));
        }
        let row=|totals:&FamilyTotals| serde_json::json!({"roster":totals.roster,"raw_exact":totals.raw,
            "projection_equal":totals.projection_equal,"normalized":totals.normalized,"open":totals.open,"first_open":totals.first_open,
            "matched":totals.roster>0&&totals.normalized==totals.roster&&totals.open==0});
        serde_json::json!({"scope":"paired_family_logical_argv","matched":self.totals.iter().all(|t|t.roster>0&&t.open==0),
            "release_graph_sha256":hex::encode(self.graph_sha256),"sidecar_sha256":hex::encode(self.evidence),
            "families":{"CargoBuildScriptRun":row(&self.totals[0]),"CppCompile":row(&self.totals[1])},
            "cpp_first_open_detail":self.totals[1].cpp_first_open_detail})
    }
}

fn file_kind(output:&ActionOutput)->FieldArtifactKind {
    match output.kind(){ActionOutputKind::File=>FieldArtifactKind::File,ActionOutputKind::Directory=>FieldArtifactKind::Directory,
        _=>FieldArtifactKind::Other}
}

// Borrow the actual action and rendered words. Only one short-lived action
// field table is materialized; its coordinates are from the declared input
// visitor and the original fully paired graph. No global path substitution.
fn capture_slug_rendered_fields(
    ordinal:usize,action:&ConfiguredAction,argv:&[String],slug:&EdgeGraph,
    coordinate:&dyn Fn(&AnalysisArtifact)->Option<(u32,u32)>,work:&mut usize,
) -> Result<CapturedSpawnFields,&'static str> {
    if *work==0 {return Err("slug_field_work");}
    // The existing bounded declared-input walker may finish its current
    // action after our callback refuses. No subsequent action is admitted
    // when the comparison's own aggregate operation allowance is exhausted.
    let mut bytes=ProjectionBudget::default();
    for word in argv {bytes.charge(word.len()).ok_or("slug_field_bytes")?;}
    let paired_slot=|producer:usize,output:&ActionOutput| -> Result<usize,&'static str> {
        slug.actions.get(producer).ok_or("slug_producer_coordinate")?.outputs.binary_search_by(|path| match path {
            OutputPath::Bin(path)=>path.as_str().cmp(output.root_relative_path()),OutputPath::Other(_)=>std::cmp::Ordering::Greater,
        }).map_err(|_|"slug_output_coordinate")
    };
    let row=slug.actions.get(ordinal).ok_or("slug_action_coordinate")?;
    if row.source_inputs.len()>MAX_FIELDS {return Err("slug_field_count");}
    let mut sources=BTreeSet::new();
    for &slot in &row.source_inputs {
        *work=work.checked_sub(1).ok_or("slug_field_work")?;
        sources.insert(slug.source_paths.get(slot as usize).ok_or("slug_source_coordinate")?.as_str());
    }
    let mut inputs=std::collections::BTreeMap::new();
    let refusal=std::cell::Cell::new(None);
    let mut visit=|artifact:&AnalysisArtifact| {
        if *work==0 {refusal.set(Some("slug_field_work"));return;}
        *work-=1;
        if refusal.get().is_some(){return;}
        let result=(|| {
            let (producer,kind)=match artifact {
                AnalysisArtifact::Derived {output,..}=>{
                    let (producer,_)=coordinate(artifact).ok_or("slug_producer_coordinate")?;
                    let producer=producer as usize;
                    let slot=paired_slot(producer,output)?;
                    let packed=InputRef::Produced{action:producer,output:slot}.pack().map_err(|_|"slug_input_coordinate")?;
                    if !row.inputs.as_ref().is_some_and(|values|values.binary_search(&packed).is_ok()){return Err("slug_input_membership");}
                    (Some((producer,slot)),file_kind(output))
                }
                AnalysisArtifact::Source(_)=>(None,FieldArtifactKind::File),
                AnalysisArtifact::WorkspaceStatus(_)=>return Ok(()),
            };
            let path=artifact.path();
            bytes.charge(path.len()).ok_or("slug_field_bytes")?;
            if producer.is_none() {
                *work=work.checked_sub(sources.len().max(1).ilog2() as usize+2).ok_or("slug_field_work")?;
                if !sources.contains(path.as_ref()) {return Err("slug_source_membership");}
            }
            *work=work.checked_sub(inputs.len().max(1).ilog2() as usize+2).ok_or("slug_field_work")?;
            if inputs.len()>=MAX_FIELDS && !inputs.contains_key(path.as_ref()) {return Err("slug_field_count");}
            if inputs.insert(path.into_owned(),(producer,kind)).is_some_and(|old|old!=(producer,kind)) {return Err("slug_input_path_conflict");}
            Ok(())
        })();
        if let Err(reason)=result {refusal.set(Some(reason));}
    };
    if let Some(spawn)=action.spawn_spec() {crate::runtime::spawn_query_inputs::visit_declared_artifacts(spawn,&mut visit).map_err(|_|"slug_input_traversal")?;}
    else if let Some(cpp)=action.cpp_compile_spec(){for role in [cpp.mandatory_spawn_inputs(),cpp.cache_key_inputs(),cpp.declared_headers()] {role.visit(&mut visit).map_err(|_|"slug_input_traversal")?;if refusal.get().is_some(){break;}}}
    else{return Err("slug_fields");}
    if let Some(reason)=refusal.get(){return Err(reason);}
    let inputs=inputs.into_iter().map(|(path,(producer,kind))|CapturedArtifact{path,producer,kind}).collect();
    let primary=paired_slot(ordinal,action.outputs().first().ok_or("slug_primary_artifact")?)?;
    let outputs=action.outputs().iter().map(|output|{
        bytes.charge(output.path().len()).ok_or("slug_field_bytes")?;
        Ok(CapturedArtifact{path:output.path().to_owned(),kind:file_kind(output),producer:Some((ordinal,paired_slot(ordinal,output)?))})
    }).collect::<Result<_,&'static str>>()?;
    Ok(CapturedSpawnFields{action:ordinal,primary,argv:argv.to_vec(),fixed:Vec::new(),inputs,outputs})
}

impl FamilyCommandObserver for FamilyComparison<'_> {
    fn spawn(&mut self,ordinal:u32,action:&ConfiguredAction,argv:&[String],coordinate:&dyn Fn(&AnalysisArtifact)->Option<(u32,u32)>,cargo_authority:bool) {
        if action.spawn_spec().is_none_or(|spawn|spawn.mnemonic()!=FAMILY){return;}
        let ordinal=ordinal as usize;
        let result=(|| {
            let mut raw=raw_fingerprint(argv.iter())?;
            if cargo_authority && let Ok(fields)=capture_slug_rendered_fields(ordinal,action,argv,self.slug,coordinate,&mut self.work) {
                raw.normalized=cargo_fingerprint(&fields,Some(&self.inverse),&|index|self.runner(index));
            }
            Ok(raw)
        })();
        self.record(ordinal,CommandFamily::Cargo,result);
    }
    fn cpp(&mut self,ordinal:u32,view:ConfiguredCppCompileActionView<'_>,options:&[compact_str::CompactString],origins:Option<&[CppWordOrigin]>,coordinate:&dyn Fn(&AnalysisArtifact)->Option<(u32,u32)>) {
        let ordinal=ordinal as usize;
        let result=(|| {
            if options.len()>=MAX_FIELDS||options.iter().try_fold(view.data().selected_tool.len(),|n,word|n.checked_add(word.len())).is_none_or(|n|n>MAX_FIELD_BYTES){return Err(FAMILY_REFUSAL);}
            let argv:Vec<String>=std::iter::once(view.data().selected_tool.as_str()).chain(options.iter().map(|x|x.as_str())).map(str::to_owned).collect();
            let raw=raw_fingerprint(argv.iter())?;
            let issue=|code|CppIssue::new(code,None,"command");
            let Some(origins)=origins else {return Ok(raw.cpp(Err(issue("origin_roster"))));};
            if origins.len()!=options.len(){return Ok(raw.cpp(Err(issue("origin_roster"))));}
            // The Bazel admission reserved both copies. A different word
            // count is independently visible without a second trace allocation.
            let trace=self.pending.get(&ordinal).and_then(|(_,_,expected)|expected.as_ref().ok())
                .and_then(|expected|expected.cpp_words.as_ref()).is_some_and(|words|words.len()==raw.words);
            let source=view.source().path();
            let proof=capture_slug_rendered_fields(ordinal,view.action(),&argv,self.slug,coordinate,&mut self.work)
                .map_err(issue).and_then(|fields|cpp_fingerprint(&fields,Some(&self.inverse),
                    Some([source.as_ref(),view.object_output().path(),view.dotd_output().path()]),Some(origins),trace));
            Ok(raw.cpp(proof))
        })();
        self.record(ordinal,CommandFamily::Cpp,result);
    }
}

#[test]
fn family_cpp_roles_only_normalize_exact_source_object_and_dotd() {
    fn check(root: &str, foreign: bool, repeat: bool, unmodeled:bool) -> Option<ProjectionFingerprint> {
        let object=format!("{root}/object.o");
        let dotd=format!("{root}/object.d");
        let argv=vec!["gcc".into(),"-c".into(),"pkg/source.cc".into(),"-o".into(),object.clone(),
            "-MF".into(),if foreign {format!("{root}/foreign.d")} else {dotd.clone()},format!("-frandom-seed={object}")];
        let mut argv=argv;
        if unmodeled {argv.push("-Iexternal/headers".into());}
        if repeat {argv.extend(["-MF".into(),dotd.clone()]);}
        let inputs=[FieldArtifact{path:"gcc",id:FieldArtifactId::Source("gcc"),kind:FieldArtifactKind::File},FieldArtifact{path:"pkg/source.cc",id:FieldArtifactId::Source("pkg/source.cc"),kind:FieldArtifactKind::File}];
        let object_id=FieldArtifactId::Produced{action:2,output:1};
        let outputs=[FieldArtifact{path:&dotd,id:FieldArtifactId::Produced{action:2,output:0},kind:FieldArtifactKind::File},
            FieldArtifact{path:&object,id:object_id,kind:FieldArtifactKind::File}];
        cpp_normalized(&DeclaredSpawnFields{argv:&argv,fixed:&[],inputs:&inputs,outputs:&outputs,primary:object_id},Some(["pkg/source.cc",&object,&dotd]))
    }
    let left=check("bazel-out/opt/bin",false,false,false).unwrap();
    assert!(left.complete);
    assert_eq!(Some(left),check("bazel-out/slug/bin",false,false,false));
    let partial=check("bazel-out/opt/bin",false,false,true).unwrap();
    assert!(!partial.complete);
    assert_eq!(Some(partial),check("bazel-out/slug/bin",false,false,true));
    assert!(check("bazel-out/slug/bin",true,false,false).is_none());
    assert!(check("bazel-out/slug/bin",false,true,false).is_none());
    let fingerprint=|normalized| CommandFingerprint { words:9,raw:[0;32],normalized,cpp_issue:None,cpp_words:None };
    let mut totals=FamilyTotals::default();
    assert_eq!(compare_family_words(&mut totals,&Ok(fingerprint(Some(partial))),&Ok(fingerprint(Some(partial)))),Some("command_roles_incomplete"));
    assert_eq!(compare_family_words(&mut totals,&Ok(fingerprint(Some(left))),&Ok(fingerprint(None))),Some("command_words_differ_or_unmodeled"));
    assert_eq!((totals.raw,totals.projection_equal,totals.normalized),(2,1,0));
    assert_eq!(compare_family_words(&mut totals,&Ok(fingerprint(Some(left))),&Ok(fingerprint(Some(left)))),None);
    assert_eq!((totals.raw,totals.projection_equal,totals.normalized),(3,2,1));
}

#[test]
fn family_cpp_directory_roles_require_exact_origin_and_declared_tree() {
    use CppWordOrigin::*;
    fn proof(root:&str, origin:CppWordOrigin, declared:bool) -> CommandFingerprint {
        let object=format!("{root}/object.o");
        let dotd=format!("{root}/object.d");
        let include=format!("{root}/headers");
        let argv=vec!["gcc".into(),"-c".into(),"pkg/source.cc".into(),"-o".into(),object.clone(),"-MF".into(),dotd.clone(),format!("-I{include}")];
        let mut inputs=vec![FieldArtifact{path:"gcc",id:FieldArtifactId::Source("gcc"),kind:FieldArtifactKind::File},
            FieldArtifact{path:"pkg/source.cc",id:FieldArtifactId::Source("pkg/source.cc"),kind:FieldArtifactKind::File}];
        if declared {inputs.push(FieldArtifact{path:&include,id:FieldArtifactId::Produced{action:4,output:0},kind:FieldArtifactKind::Directory});}
        inputs.sort_unstable_by_key(|row|row.path);
        let primary=FieldArtifactId::Produced{action:2,output:1};
        let outputs=[FieldArtifact{path:&dotd,id:FieldArtifactId::Produced{action:2,output:0},kind:FieldArtifactKind::File},
            FieldArtifact{path:&object,id:primary,kind:FieldArtifactKind::File}];
        let origins=[Literal,Source,Literal,Object,Literal,Dotd,origin];
        let projection=cpp_project(&DeclaredSpawnFields{argv:&argv,fixed:&[],inputs:&inputs,outputs:&outputs,primary},
            Some(["pkg/source.cc",&object,&dotd]),Some(&origins),true);
        raw_fingerprint(argv.iter()).unwrap().cpp(projection)
    }
    let left=proof("bazel-out/opt/bin",Include,true);
    let right=proof("bazel-out/slug/bin",Include,true);
    assert_ne!(left.raw,right.raw);
    assert!(left.normalized.is_some_and(|row|row.complete));
    assert_eq!(left.normalized,right.normalized);
    let foreign=proof("bazel-out/slug/bin",Include,false);
    let unproved=proof("bazel-out/slug/bin",Unknown,true);
    for (value,reason) in [(foreign,"declared_artifact_unavailable"),(unproved,"expansion_origin_unproved")] {
        assert!(value.normalized.is_some_and(|row|!row.complete));
        assert_eq!(value.cpp_issue.unwrap().json(),serde_json::json!([reason,7,"include"]));
        let detail=cpp_open_detail([1,2],&Ok(proof("bazel-out/opt/bin",Include,true)),&Ok(value));
        assert_eq!(detail["same_proved_words"],7);
        assert_eq!(detail["word_difference"][0],7);
        assert_eq!(detail["authority"][1][0],reason);
    }
}
