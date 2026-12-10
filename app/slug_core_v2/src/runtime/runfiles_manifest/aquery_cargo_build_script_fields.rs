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
