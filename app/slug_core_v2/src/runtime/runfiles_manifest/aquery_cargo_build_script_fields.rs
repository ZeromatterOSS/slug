//! Declared CargoBuildScriptRun field comparison for rules_rust 0.73.0.

use std::collections::BTreeSet;

use crate::runtime::aquery_receipt::rustc_wrapper::{FamilyPaths, FamilyRequest, LogicalWords};

#[path = "aquery_rustc_family_words.rs"]
pub(super) mod ordered;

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

        // Independent family fixed-map projection sees only the existing
        // declared File slots and the exact runfiles Directory; opaque keys
        // remain literal even when they resemble a generated path.
        fn roles(fixture: &Fixture, owner: &str, authorize: bool) -> Box<FixedRoleFingerprint> {
            fixture.with_fields(|fields| {
                let argv=project_argv(fields).unwrap();
                project_fixed_roles(fields,owner,argv.runfiles,fields.fixed.iter().map(|(k,v)|Some((k.as_str(),v.as_str()))),
                    |_,_|authorize, |_|true, &mut FixedRoleBudget::default()).unwrap()
            })
        }
        let owner = "@@//pkg:build_script";
        let a=roles(&left,owner,true);
        let b=roles(&right,owner,true);
        // The existing fixture also carries an authored protoc path which
        // this generic codec cannot normalize.
        assert_ne!(a.sorted,b.sorted);
        assert_ne!(a.ordered,b.ordered);
        assert_eq!(a.proved & b.proved,0b1_1111);
        assert_ne!(a.mapped[1],roles(&right,owner,false).mapped[1]);
        let mut totals=FixedRoleTotals::default();
        totals.compare([2,3],Some(&a),Some(&b));
        assert_eq!(totals.maps,0);
        assert_eq!(totals.fields,[[1,1];5]);

        // The unrelated authored override remains literal on both sides.
        // The changed key order remains independently observable.
        right.fixed.last_mut().unwrap().1=left.fixed.last().unwrap().1.clone();
        let b=roles(&right,owner,true);
        assert_eq!(a.sorted,b.sorted);
        assert_ne!(a.ordered,b.ordered);
        right.fixed.swap(3,4);
        let b=roles(&right,owner,true);
        assert_eq!(a.ordered,b.ordered);
        let mut totals=FixedRoleTotals::default();
        totals.compare([2,3],Some(&a),Some(&b));
        assert_eq!((totals.maps,totals.ordered),(1,1));
        right.fixed[5].1.push_str(r"--sysroot=other");
        assert_ne!(a.sorted,roles(&right,owner,true).sorted);

        // A crate-universe root package retains exactly its authored final
        // slash, while the distinct side-local runfiles directories are
        // already bound to the same declared output coordinate.
        let repository = "rules_rust++crate+slug_crates__serde-1.0.0";
        let owner = format!("@@{repository}//:build_script");
        let mut left = Fixture::new("bazel-out/k8-fastbuild/bin/pkg");
        let mut right = Fixture::new("bazel-out/slug-config/bin/pkg");
        for fixture in [&mut left, &mut right] {
            fixture.fixed[1].1 = format!("{}/script.cargo_runfiles/{repository}/", fixture.root);
        }
        right.fixed.last_mut().unwrap().1 = left.fixed.last().unwrap().1.clone();
        let prior = roles(&left, &owner, true);
        let matched = roles(&right, &owner, true);
        assert_eq!(prior.proved & matched.proved, 0b1_1111);
        assert_eq!(prior.mapped[4], matched.mapped[4]);
        assert_eq!(prior.ordered, matched.ordered);
        assert_eq!(prior.sorted, matched.sorted);
        let mut totals = FixedRoleTotals::default();
        totals.compare([2, 3], Some(&prior), Some(&matched));
        assert_eq!((totals.maps, totals.ordered), (1, 1));
        let original = right.fixed[1].1.clone();
        for wrong in [
            original.trim_end_matches('/').to_owned(),
            format!("{original}/"),
            format!("{original}wrong"),
            format!("{}/script.cargo_runfiles/foreign/", right.root),
            format!("{}/other.cargo_runfiles/{repository}/", right.root),
        ] {
            right.fixed[1].1 = wrong;
            let refused = roles(&right, &owner, true);
            assert_eq!(refused.proved & (1 << 4), 0);
            assert_ne!(prior.sorted, refused.sorted);
        }
        right.fixed[1].1 = original;
        assert_eq!(roles(&right, "@@foreign//:build_script", true).proved & (1 << 4), 0);
        assert_eq!(roles(&right, &format!("@@{repository}//wrong:build_script"), true).proved & (1 << 4), 0);
        assert_eq!(cargo_manifest_suffix("@@//:build_script", "dir", "dir/_main/"), Some("_main/"));
        assert_eq!(cargo_manifest_suffix("@@//pkg/nested:build_script", "dir", "dir/_main/pkg/nested"), Some("_main/pkg/nested"));
        assert_eq!(cargo_manifest_suffix("@@//pkg:build_script", "dir", "dir/_main/pkg/"), None);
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
    fixed_roles: Option<Box<FixedRoleFingerprint>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct ProjectionFingerprint {
    digest: [u8; 32],
    complete: bool,
    cpp_configured_gcc_path_only: bool,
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
    Ok(CommandFingerprint { words: count, raw: hash.finalize().into(), normalized: None, cpp_issue: None, cpp_words: None, fixed_roles: None })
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

fn cargo_normalized(argv: Argv<'_>, runner: &impl Fn(usize) -> bool) -> Option<ProjectionFingerprint> {
    use sha2::{Digest, Sha256};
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
    Some(ProjectionFingerprint {
        digest: hash.finalize().into(),
        complete: true,
        cpp_configured_gcc_path_only: false,
    })
}


// Independent, bounded fixed-map proof over the already admitted action and
// declaration pairing. This never modifies the raw fixed-environment verdict.
// Only the pinned Cargo rule's known environment slots receive typed roles.
// Unknown fields, including arbitrary OUT_DIR overrides and C/C++ flags,
// remain exact literal strings; no path-substring replacement is performed.
const FIXED_ROLE_NAMES: [&str; 5] = [
    "CARGO",
    "RUSTC",
    "RUSTDOC",
    "CARGO_ENCODED_RUSTFLAGS",
    "CARGO_MANIFEST_DIR",
];

struct FixedRoleBudget {
    fields: usize,
    bytes: usize,
    work: usize,
}
impl Default for FixedRoleBudget {
    fn default() -> Self {
        Self {
            fields: MAX_FIELDS,
            bytes: MAX_FIELD_BYTES,
            work: super::edges::MAX_INPUT_WORK,
        }
    }
}
impl FixedRoleBudget {
    fn take(&mut self, fields: usize, bytes: usize, work: usize) -> Option<()> {
        self.fields = self.fields.checked_sub(fields)?;
        self.bytes = self.bytes.checked_sub(bytes)?;
        self.work = self.work.checked_sub(work)?;
        Some(())
    }
}

struct FixedRoleFingerprint {
    sorted: [u8; 32],
    ordered: [u8; 32],
    raw: [[u8; 32]; 5],
    mapped: [[u8; 32]; 5],
    present: u8,
    proved: u8,
}

fn safe_relative(path: &str) -> bool {
    !path.is_empty()
        && !path.contains(['\\', '\0', '\n', '\r'])
        && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

// Pinned rules_rust cargo/private/cargo_build_script.bzl:385–401 uses
// the exact canonical owner repository and package to form this value.
// For the root package the final slash is authored by the format string.
// Both callers already own the matched canonical EdgeAction label; the
// main repository's workspace component is the pinned Bzlmod `_main`.
fn cargo_manifest_suffix<'a>(owner: &str, runfiles: &str, value: &'a str) -> Option<&'a str> {
    let (repository, target) = owner.strip_prefix("@@")?.split_once("//")?;
    let (package, name) = target.split_once(':')?;
    if name.is_empty()
        || (!repository.is_empty() && (!safe_relative(repository) || repository.contains('/')))
        || (!package.is_empty() && !safe_relative(package))
    {
        return None;
    }
    let workspace = if repository.is_empty() {
        "_main"
    } else {
        repository
    };
    let suffix = value.strip_prefix(runfiles)?.strip_prefix('/')?;
    (suffix.strip_prefix(workspace)?.strip_prefix('/')? == package).then_some(suffix)
}

fn project_fixed_roles<'a>(
    fields: &DeclaredSpawnFields<'_>,
    owner: &str,
    runfiles: FieldArtifact<'_>,
    rows: impl ExactSizeIterator<Item = Option<(&'a str, &'a str)>>,
    authorize: impl Fn(usize, FieldArtifact<'_>) -> bool,
    sysroot: impl Fn(&str) -> bool,
    budget: &mut FixedRoleBudget,
) -> Option<Box<FixedRoleFingerprint>> {
    use sha2::{Digest, Sha256};
    let count = rows.len();
    // Small fixed maps are the pinned Cargo rule's expected shape. The
    // independent aggregate budget also owns all retained fingerprints and
    // pair scratch, including refusals. No fallback allocation is hidden.
    if count == 0 || count > 256 {
        return None;
    }
    budget.take(
        count,
        count
            .checked_mul(std::mem::size_of::<(&str, &str, [u8; 32])>())?
            .checked_add(std::mem::size_of::<FixedRoleFingerprint>())?,
        count,
    )?;
    let mut values = Vec::new();
    values.try_reserve_exact(count).ok()?;
    for row in rows {
        let (key, value) = row?;
        budget.take(
            0,
            key.len().checked_add(value.len())?,
            1 + key.len().div_ceil(64) + value.len().div_ceil(64),
        )?;
        if key.is_empty() || key.contains(['=', '\0']) || value.contains('\0') {
            return None;
        }
        values.push((key, value, [0u8; 32]));
    }
    if values.len() != count {
        return None;
    }
    // At most five exact name lookups and three binary File lookups.
    budget.take(
        0,
        0,
        5 * count + 3 * (fields.inputs.len().max(1).ilog2() as usize + 2),
    )?;
    let input = |role: usize| {
        let value = values.iter().find(|row| row.0 == FIXED_ROLE_NAMES[role])?.1;
        let path = if role == 0 {
            value.strip_prefix("${pwd}/")?
        } else {
            value
        };
        let file = artifact(fields.inputs, path, None)?;
        if !matches!(file.id, FieldArtifactId::Produced { .. })
            || file.kind == FieldArtifactKind::Directory
            || !authorize(role, file)
        {
            return None;
        }
        Some(file)
    };
    let tools = [input(0), input(1), input(2)];
    // Borrowed paths/IDs are independent of the temporary ordered map.
    let mut proof = FixedRoleFingerprint {
        sorted: [0; 32],
        ordered: [0; 32],
        raw: [[0; 32]; 5],
        mapped: [[0; 32]; 5],
        present: 0,
        proved: 0,
    };
    let mut ordered = Sha256::new();
    ordered.update(b"slug.stage103.cargo-fixed-roles\0v1");
    ordered.update((count as u32).to_be_bytes());
    for (key, value, digest) in &mut values {
        let mut hash = Sha256::new();
        write_raw_word(&mut hash, key);
        let role = FIXED_ROLE_NAMES.iter().position(|name| *name == *key);
        let mut typed = false;
        match role {
            Some(role @ 0..=2) => {
                if let Some(file) = tools[role] {
                    write_role(
                        &mut hash,
                        if role == 0 { "${pwd}/" } else { "" },
                        file.id,
                        None,
                        "",
                    );
                    typed = true;
                }
            }
            Some(3) => {
                let payload = value.strip_prefix("--sysroot=${pwd}/");
                if let (Some(payload), Some(rustc), Some(rustdoc)) = (payload, tools[1], tools[2]) {
                    let (root, flags) = payload
                        .split_once(r"\x1f")
                        .map_or((payload, None), |(root, flags)| (root, Some(flags)));
                    if safe_relative(root)
                        && sysroot(root)
                        && rustc.id != rustdoc.id
                        && rustc.path.strip_prefix(root) == Some("/bin/rustc")
                        && rustdoc.path.strip_prefix(root) == Some("/bin/rustdoc")
                    {
                        hash.update([2]);
                        write_role(&mut hash, "--sysroot=${pwd}/", rustc.id, None, "/bin/rustc");
                        write_role(&mut hash, "", rustdoc.id, None, "/bin/rustdoc");
                        hash.update([u8::from(flags.is_some())]);
                        if let Some(flags) = flags {
                            write_raw_word(&mut hash, flags);
                        }
                        typed = true;
                    }
                }
            }
            Some(4) => {
                // Pay the additional bounded owner-coordinate comparison.
                // A foreign directory, repo, or package remains literal.
                budget.take(0, 0, owner.len().checked_add(1)?)?;
                if let Some(suffix) = cargo_manifest_suffix(owner, runfiles.path, value) {
                    write_role(
                        &mut hash,
                        "/",
                        runfiles.id,
                        Some(FieldArtifactKind::Directory),
                        suffix,
                    );
                    typed = true;
                }
            }
            _ => {}
        }
        if !typed {
            write_raw_word(&mut hash, value);
        }
        *digest = hash.finalize().into();
        ordered.update(*digest);
        if let Some(role) = role {
            proof.present |= 1 << role;
            proof.raw[role] = Sha256::digest(value.as_bytes()).into();
            if typed {
                proof.proved |= 1 << role;
                proof.mapped[role] = *digest;
            }
        }
    }
    // Preserve and compare declaration order separately from unordered values.
    budget.take(0, 0, count * count)?;
    values.sort_unstable_by_key(|row| row.0);
    if values.windows(2).any(|pair| pair[0].0 == pair[1].0) {
        return None;
    }
    let mut sorted = Sha256::new();
    sorted.update(b"slug.stage103.cargo-fixed-roles\0v1");
    sorted.update((count as u32).to_be_bytes());
    for (_, _, digest) in values {
        sorted.update(digest);
    }
    proof.sorted = sorted.finalize().into();
    proof.ordered = ordered.finalize().into();
    Some(Box::new(proof))
}

#[derive(Default)]
struct FixedRoleTotals {
    attempted: usize,
    captured: usize,
    maps: usize,
    ordered: usize,
    fields: [[usize; 2]; 5],
    first_open: Option<[usize; 2]>,
}
impl FixedRoleTotals {
    fn compare(
        &mut self,
        pair: [usize; 2],
        left: Option<&FixedRoleFingerprint>,
        right: Option<&FixedRoleFingerprint>,
    ) {
        self.attempted += 1;
        if let (Some(left), Some(right)) = (left, right) {
            self.captured += 1;
            let mut matched = 0;
            for role in 0..5 {
                let bit = 1 << role;
                if left.present & right.present & bit != 0 && left.raw[role] != right.raw[role] {
                    self.fields[role][0] += 1;
                    if left.proved & right.proved & bit != 0
                        && left.mapped[role] == right.mapped[role]
                    {
                        self.fields[role][1] += 1;
                        matched += 1;
                    }
                }
            }
            if matched != 0 && left.sorted == right.sorted {
                self.maps += 1;
                if left.ordered == right.ordered {
                    self.ordered += 1;
                    return;
                }
            }
        }
        self.first_open.get_or_insert(pair);
    }
    fn report(self, unresolved: usize) -> serde_json::Value {
        serde_json::json!({"scope":"paired_cargo_fixed_environment_roles_v1",
            "matched":unresolved!=0 && self.ordered==unresolved,
            "raw_unresolved":unresolved,"attempted":self.attempted,
            "captured":self.captured,"normalized_maps":self.maps,"normalized_ordered":self.ordered,
            "fields":FIXED_ROLE_NAMES.into_iter().zip(self.fields).collect::<std::collections::BTreeMap<_,_>>(),
            "first_open":self.first_open})
    }
}

struct SlugFixedTools<'a> {
    tools: [Option<(&'a str, usize, usize)>; 3],
    sysroot: Option<&'a str>,
}
impl<'a> SlugFixedTools<'a> {
    fn new(
        action: &'a ConfiguredAction,
        slug: &EdgeGraph,
        inverse: &[usize],
        coordinate: &dyn Fn(&AnalysisArtifact) -> Option<(u32, u32)>,
        roster: &super::fixed_environment::FixedRoleRoster,
        budget: &mut FixedRoleBudget,
    ) -> Option<Self> {
        use slug_build_api_v2::AnalysisValueKind;
        let view =
            slug_analysis_v2::ConfiguredSpawnActionView::from_configured_action(action).ok()?;
        let rows = view.context().toolchain()?.rows();
        let (_, row) =
            crate::runtime::aquery_receipt::selected_rust_toolchain(rows, &mut budget.work).ok()?;
        let selected = row.selected()?;
        let info = selected.info();
        if !info.identity().is_builtin("ToolchainInfo") {
            return None;
        }
        budget.take(0, 0, 5 * info.fields().len())?;
        let expected_owner = selected.actual_implementation().artifact_owner();
        let tool = |key: &str, budget: &mut FixedRoleBudget| {
            let AnalysisValueKind::Artifact(file @ AnalysisArtifact::Derived { owner, output }) =
                info.field(key)?.kind()
            else {
                return None;
            };
            budget.take(
                0,
                0,
                3 + owner.configuration().len().div_ceil(64) + output.path().len().div_ceil(64),
            )?;
            if owner != &expected_owner || output.kind() != ActionOutputKind::File {
                return None;
            }
            let (producer, _) = coordinate(file)?;
            let producer = producer as usize;
            if !roster.executable(producer) {
                return None;
            }
            let row = slug.actions.get(producer)?;
            let slot = row
                .outputs
                .binary_search_by(|path| match path {
                    OutputPath::Bin(path) => path.as_str().cmp(output.root_relative_path()),
                    OutputPath::Other(_) => std::cmp::Ordering::Greater,
                })
                .ok()?;
            Some((output.path(), *inverse.get(producer)?, slot))
        };
        let tools = [
            tool("cargo", budget),
            tool("rustc", budget),
            tool("rust_doc", budget),
        ];
        budget.take(0, 0, 3 + expected_owner.configuration().len().div_ceil(64))?;
        let sysroot = if matches!(
            info.field("_toolchain_generated_sysroot").map(|v| v.kind()),
            Some(AnalysisValueKind::Boolean(true))
        ) {
            match (
                info.field("sysroot").map(|v| v.kind()),
                info.field("sysroot_anchor").map(|v| v.kind()),
            ) {
                (
                    Some(AnalysisValueKind::String(root)),
                    Some(AnalysisValueKind::Artifact(AnalysisArtifact::Derived { owner, output })),
                ) if owner == &expected_owner
                    && output.kind() == ActionOutputKind::File
                    && output
                        .path()
                        .rsplit_once('/')
                        .is_some_and(|(parent, _)| parent == root) =>
                {
                    Some(root)
                }
                _ => None,
            }
        } else {
            None
        };
        Some(Self { tools, sysroot })
    }
    fn tool(&self, role: usize, artifact: FieldArtifact<'_>) -> bool {
        self.tools
            .get(role)
            .copied()
            .flatten()
            .is_some_and(|(path, action, output)| {
                artifact.path == path
                    && artifact.id == (FieldArtifactId::Produced { action, output })
            })
    }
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

#[derive(Clone, Copy)]
struct CppRoots<'a> {
    owner: &'a str,
    outputs: &'a [OutputPath],
    // Slug's independently typed root; Bazel supplies the two actual raw
    // File paths and their already paired bin-relative coordinates.
    typed_bin: Option<&'a str>,
}

fn canonical_path_component(value: &str) -> bool {
    !value.is_empty() && value != "." && value != ".."
        && value.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b,b'_'|b'-'|b'.'|b'+'|b'~'))
}

fn selected_tool_path(path: &str) -> bool {
    // The native selected-tool operand is itself observable. Exact lexical
    // equality proves this command word only, without claiming File/content
    // authority or rewriting a path. Bare PATH lookup stays open.
    path.contains('/') && !path.is_empty()
        && path.strip_prefix('/').unwrap_or(path).split('/').all(canonical_path_component)
}

fn cpp_literal_control(word: &str, origin: impl Fn(CppWordOrigin)->bool) -> bool {
    // No normalized string substitution. Slug's actual native expansion
    // must supply literal chunks, or the known preprocessor definition
    // variable. Bazel supplies the exact ordered observable word, and the
    // raw word commitment must agree. Unclassified path-shaped words and
    // all other variable-derived words stay open.
    if let Some(macro_text)=word.strip_prefix("-D") {
        let name=macro_text.split_once('=').map_or(macro_text,|(name,_)|name);
        let mut bytes=name.bytes();
        return bytes.next().is_some_and(|b| b.is_ascii_alphabetic() || b==b'_')
            && bytes.all(|b| b.is_ascii_alphanumeric() || b==b'_')
            && (origin(CppWordOrigin::Literal) || origin(CppWordOrigin::PreprocessorDefine)
                || (!word.contains('/') && !word.contains('\\') && origin(CppWordOrigin::UserCompileFlag)));
    }
    !word.contains('/') && !word.contains('\\')
        && (origin(CppWordOrigin::Literal)
            || (word.starts_with('-') && !word.contains('=')
                && !["-B", "-L", "-I", "-F"].iter().any(|prefix| word.starts_with(*prefix))
                && origin(CppWordOrigin::UserCompileFlag)))
}

fn compiler_parent_word(tool:&str,path:&str)->bool {
    // Unix autoconfigure emits -B from the absolute selected compiler's
    // dirname. These exact lexical words compare only the invocation, not
    // the filesystem contents or toolchain directory as a declared artifact.
    tool.starts_with('/') && path.starts_with('/') && selected_tool_path(tool)
        && selected_tool_path(path) && tool.rsplit_once('/').is_some_and(|(parent,_)|parent==path)
}

fn cpp_output_bin<'a>(fields: &DeclaredSpawnFields<'a>, roots: CppRoots<'_>) -> Option<&'a str> {
    let mut bin = None;
    if roots.outputs.len() != fields.outputs.len() { return None; }
    let FieldArtifactId::Produced {action: primary_action, ..} = fields.primary else {return None;};
    for file in fields.outputs {
        let FieldArtifactId::Produced { action, output } = file.id else { return None; };
        if action != primary_action {return None;}
        let OutputPath::Bin(relative) = roots.outputs.get(output)? else { return None; };
        let root = file.path.strip_suffix(relative.as_str())?.strip_suffix('/')?;
        let mut components = root.split('/');
        if components.next() != Some("bazel-out") || !components.next().is_some_and(canonical_path_component)
            || components.next() != Some("bin") || components.next().is_some()
            || roots.typed_bin.is_some_and(|typed| typed != root)
            || bin.is_some_and(|previous| previous != root)
        { return None; }
        bin = Some(root);
    }
    bin
}

#[derive(Clone, Copy)]
struct CppOwnerRoots<'a, 'b> {
    bin: &'a str,
    repo: &'b str,
}

fn cpp_owner_roots<'a, 'b>(fields: &DeclaredSpawnFields<'a>, roots: CppRoots<'b>) -> Option<CppOwnerRoots<'a, 'b>> {
    let (repo, label) = roots.owner.strip_prefix("@@")?.split_once("//")?;
    if label.is_empty() || (!repo.is_empty() && !canonical_path_component(repo)) { return None; }
    let bin = cpp_output_bin(fields, roots)?;
    if !repo.is_empty() {
        let suffix_matches = |path: &str| path.strip_prefix("external/")
            .and_then(|path| path.strip_prefix(repo)).is_some_and(|tail| tail.starts_with('/') && tail.len()>1);
        if !roots.outputs.iter().all(|output| matches!(output,OutputPath::Bin(path) if suffix_matches(path))) {return None;}
    }
    Some(CppOwnerRoots {bin,repo})
}

impl<'b> CppOwnerRoots<'_, 'b> {
    fn role(self, path: &str) -> Option<(&'static str, &'b str)> {
        let repo_path = |path: &str| if self.repo.is_empty() { matches!(path,""|".") }
            else { path.strip_prefix("external/") == Some(self.repo) };
        if repo_path(path) { return Some(("owner_repo_root",self.repo)); }
        // The pinned rules_cc helper supplies exactly repo_path and
        // get_relative_path(binfiles_dir, repo_path). No other generated
        // directory prefix is projected here.
        if self.repo.is_empty() {
            (path == self.bin).then_some(("owner_bin_root",self.repo))
        } else {
            path.strip_prefix(self.bin)?.strip_prefix('/').filter(|path| repo_path(path))
                .map(|_|("owner_bin_root",self.repo))
        }
    }
}

fn write_cpp_owner_root(hash: &mut sha2::Sha256, affix: &str, role: &str, repo: &str, primary: FieldArtifactId<'_>, lexical: &str) {
    use sha2::Digest;
    // A root role is distinct from an artifact role. In particular a bin
    // root is not itself a declared Directory output. Repo-root lexical
    // spelling remains exact (including the empty main repository spelling).
    hash.update([2]);
    for field in [affix, role, repo, lexical] {
        hash.update((field.len() as u32).to_be_bytes()); hash.update(field.as_bytes());
    }
    let FieldArtifactId::Produced { action, output } = primary else { unreachable!("checked C++ primary") };
    hash.update((action as u32).to_be_bytes()); hash.update((output as u32).to_be_bytes());
}

fn cpp_project(fields: &DeclaredSpawnFields<'_>, typed: Option<[&str;3]>, origins: Option<&[CppWordOrigin]>, roots: Option<CppRoots<'_>>, trace: bool) -> Result<CppProjection,CppIssue> {
    use sha2::{Digest, Sha256};
    let issue=|code,word,role| CppIssue::new(code,word,role);
    if !matches!(fields.primary,FieldArtifactId::Produced { .. }) || fields.outputs.len()!=2 || fields.outputs.iter().any(|row| row.kind!=FieldArtifactKind::File) {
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
    let mut cpp_configured_gcc_path_only = false;
    let owner_roots=roots.and_then(|roots|cpp_owner_roots(fields,roots));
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
                // Bazel CompileCommandLine.getArguments inserts a selected path.
                // A wrong-kind input at that path is not evidence of absence.
                let input = artifact(fields.inputs, word, None);
                cpp_configured_gcc_path_only =
                    roots.is_some() && word == "/usr/bin/gcc" && input.is_none();
                (
                    "compiler",
                    input
                        .filter(|file| file.kind == FieldArtifactKind::File)
                        .map(|file| ("compiler", file.id, file.kind)),
                    "declared_artifact_unavailable",
                )
            } else if let Some((role,affix,path,expected,kind,split))=directory {
                let origin=origin_matches(position,expected) && (!split || origin_matches(position-1,CppWordOrigin::Literal));
                (role,origin.then(||artifact(fields.inputs,path,Some(kind))).flatten().map(|file|(affix,file.id,file.kind)),
                    if origin {"declared_artifact_unavailable"} else {"expansion_origin_unproved"})
            } else {("literal",None,"unmodeled_word")};
            if let Some((affix,id,kind))=normalized {
                write_role(&mut hash,affix,id,Some(kind),"");
                if let Some(word_hash)=word_hash.as_mut(){write_role(word_hash,affix,id,Some(kind),"");}
                (role,true)
            } else if position==0 && roots.is_some() && selected_tool_path(word) {
                write_raw_word(&mut hash,word);
                if let Some(word_hash)=word_hash.as_mut(){write_raw_word(word_hash,word);}
                ("compiler_path",true)
            } else if let Some((role,affix,path,expected,_,split))=directory
                && matches!(role,"quote_include"|"system_include"|"include"|"framework_include")
                && origin_matches(position,expected) && (!split || origin_matches(position-1,CppWordOrigin::Literal))
                && let Some((root,repo))=owner_roots.and_then(|roots| roots.role(path))
            {
                let lexical=if root=="owner_repo_root" { path } else { "" };
                write_cpp_owner_root(&mut hash,affix,root,repo,fields.primary,lexical);
                if let Some(word_hash)=word_hash.as_mut(){write_cpp_owner_root(word_hash,affix,root,repo,fields.primary,lexical);}
                (root,true)
            } else if roots.is_some() && let Some(path)=word.strip_prefix("-B")
                && fields.argv.first().is_some_and(|tool|compiler_parent_word(tool,path))
                && (origin_matches(position,CppWordOrigin::Literal) || origin_matches(position,CppWordOrigin::ToolchainDirectory))
            {
                write_raw_word(&mut hash,word);
                if let Some(word_hash)=word_hash.as_mut(){write_raw_word(word_hash,word);}
                ("compiler_directory_path",true)
            } else {
                let control=role=="literal" && cpp_literal_control(word,|origin|origin_matches(position,origin));
                if !control { first_unproved.get_or_insert(issue(refusal,Some(position),role)); }
                write_raw_word(&mut hash,word);
                if let Some(word_hash)=word_hash.as_mut(){write_raw_word(word_hash,word);}
                (role,control)
            }
        };
        if let (Some(words),Some(word_hash))=(words.as_mut(),word_hash) { words.push(CppWordFingerprint {role,proved,sha256:word_hash.finalize().into()}); }
    }
    Ok(CppProjection {
        fingerprint: ProjectionFingerprint {
            digest: hash.finalize().into(),
            complete: first_unproved.is_none(),
            cpp_configured_gcc_path_only,
        },
        issue: first_unproved,
        words: words.map(Vec::into_boxed_slice),
    })
}

fn cpp_fingerprint(fields:&CapturedSpawnFields, inverse:Option<&[usize]>, typed:Option<[&str;3]>, origins:Option<&[CppWordOrigin]>, roots: CppRoots<'_>, trace:bool) -> Result<CppProjection,CppIssue> {
    fields.with_fields(inverse,|fields| {
        validate_fields(fields).ok_or(CppIssue::new("field_schema",None,"command"))?;
        cpp_project(fields,typed,origins,Some(roots),trace)
    }).map_err(|_|CppIssue::new("producer_coordinates",None,"command"))?
}

fn cargo_fingerprint(
    fields: &CapturedSpawnFields, inverse: Option<&[usize]>, runner: &impl Fn(usize)->bool,
    observe: impl FnOnce(&DeclaredSpawnFields<'_>, FieldArtifact<'_>),
) -> Option<ProjectionFingerprint> {
    fields.with_fields(inverse, |fields| {
        validate_fields(fields)?;
        let argv=project_argv(fields).ok()?;
        let runfiles=argv.runfiles;
        let fingerprint=cargo_normalized(argv,runner)?;
        observe(fields,runfiles);
        Some(fingerprint)
    }).ok().flatten()
}

#[cfg(test)]
fn cpp_normalized(fields:&DeclaredSpawnFields<'_>,typed:Option<[&str;3]>) -> Option<ProjectionFingerprint> {
    cpp_project(fields,typed,None,None,false).ok().map(|projection|projection.fingerprint)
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
    fixed_budget: FixedRoleBudget,
    rustc: Option<Result<RustcFamilyCapture, &'static str>>,
    roster: [usize;2],
    graph_sha256: [u8;32],
    evidence: [u8;32],
    invalid: bool,
}

// Reserve a complete path walk for every outstanding role, even repeated
// ones. Only a declared output can reach the metered path walk in bind_rustc.
fn ordered_allowance(work: usize, remaining_roles: usize, max_output_depth: usize) -> usize {
    work.saturating_sub(remaining_roles.saturating_mul(max_output_depth))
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
        Ok(Self { rows,fingerprints:Default::default(),cpp_trace_left:MAX_FIELD_BYTES - bytes.len(),fixed_budget:FixedRoleBudget::default(),rustc:None,roster,graph_sha256,evidence:Sha256::digest(bytes).into(),invalid:false })
    }
    pub(super) fn with_rustc(&mut self, bytes: Result<Vec<u8>, &'static str>) {
        self.rustc = Some(bytes.and_then(|bytes| {
            self.cpp_trace_left = self.cpp_trace_left.checked_sub(bytes.len()).ok_or(RUSTC_FAMILY_REFUSAL)?;
            RustcFamilyCapture::read(&bytes, &self.graph_sha256)
        }));
    }
    pub(super) fn bind_rustc(&mut self, primary:u32, ordinal:usize, name:&str, key:&str, config:&str, rule:&str, discovers:bool,
            resolve: impl FnMut(u32, usize)->Option<(usize,usize,String)>) {
        if let Some(Ok(capture)) = self.rustc.as_mut() {
            if let Some(family) = rustc_family_index(name) {
                if capture.bind(primary,ordinal,family,key,config,rule,discovers,resolve).is_err() { capture.invalid=true; }
            }
        }
    }
    pub(super) fn bind_ordered(
        &mut self,
        primary: u32,
        ordinal: usize,
        max_output_depth: usize,
        work: &mut usize,
        bind: impl FnOnce(ordered::Request, &mut usize) -> Result<ordered::Bound, &'static str>,
    ) {
        let Some(Ok(capture)) = self.rustc.as_mut() else {
            return;
        };
        let Some(request) = capture.requests.remove(&primary) else {
            return;
        };
        let Some((_, Some(row))) = capture.bound.get_mut(&ordinal) else {
            capture.invalid = true;
            return;
        };
        let offered = ordered_allowance(*work, capture.remaining_roles, max_output_depth);
        let mut left = offered;
        row.extended = ordered::extends_wrapper_limit(&request.operands);
        row.ordered = Some(bind(request, &mut left));
        *work -= offered - left;
    }

    pub(super) fn finish_rustc_binding(&mut self, remaining: usize) {
        if let Some(Ok(capture)) = self.rustc.as_mut()
            && let Some(ordered) = &mut capture.ordered
        {
            ordered.work = remaining;
        }
    }

    pub(super) fn refuse_rustc(&mut self) { if let Some(Ok(capture)) = self.rustc.as_mut() { capture.invalid=true; } }
    pub(super) fn wants_rustc(&self) -> bool { self.rustc.as_ref().is_some_and(Result::is_ok) }
    pub(super) fn refuse(&mut self) { self.invalid=true; }
    pub(super) fn take(&mut self, primary:u32, family:CommandFamily, key:&str, configuration:&str, rule:&str, discovers:bool) -> Option<RawFamilyCommand> {
        let row=self.rows.remove(&primary);
        if row.as_ref().is_none_or(|row| row.family!=family || row.key!=key || row.configuration!=configuration || row.rule!=rule || row.discovers!=discovers) { self.invalid=true; return None; }
        row
    }
    pub(super) fn record(&mut self, ordinal:usize, action:&super::edges::EdgeAction, row:RawFamilyCommand, fields:Result<CapturedSpawnFields,String>, runner:&impl Fn(usize)->bool,
        fixed:Option<&[serde_json::Value]>, executable:&impl Fn(usize)->bool) {
        let fingerprint=(|| {
            let mut raw=raw_fingerprint(row.argv.iter().map(|word|word.as_str().expect("validated words")))?;
            if row.family==CommandFamily::Cargo {
                if row.rule=="cargo_build_script" && let Ok(fields)=fields {
                    let mut roles=None;
                    raw.normalized=cargo_fingerprint(&fields,None,runner, |fields,runfiles| {
                        let Some(fixed)=fixed else {return;};
                        roles=project_fixed_roles(fields,&action.owner,runfiles,
                            fixed.iter().map(|row| super::bazel::environment_pair(row).ok()),
                            |_,artifact| matches!(artifact.id,FieldArtifactId::Produced { action, .. }
                                if executable(action)),
                            |_| true, &mut self.fixed_budget);
                    });
                    raw.fixed_roles=roles;
                }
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
            })).and_then(|fields|cpp_fingerprint(&fields,None,None,None,
                CppRoots { owner:&action.owner, outputs:&action.outputs, typed_bin:None },quote.is_some()));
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
use crate::runtime::aquery_receipt::{FamilyCommandObserver, FamilyRustcRolePlan};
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
    // Per-action observable tool word, exact declared executable File,
    // and at least one paired typed repository/bin include root.
    cpp_role_coverage: [usize;3],
    cpp_configured_gcc_path_only: usize,
}

// Raw equality is independent evidence. It never closes an unproved role.
fn compare_family_words(totals:&mut FamilyTotals, expected:&Result<CommandFingerprint,&'static str>, actual:&Result<CommandFingerprint,&'static str>) -> Option<&'static str> {
    match (expected,actual) {
        (Ok(a),Ok(b)) => {
            if a.words==b.words && a.raw==b.raw { totals.raw+=1; }
            if let (Some(left),Some(right))=(a.normalized,b.normalized)
                && a.words==b.words && left.digest==right.digest {
                totals.projection_equal+=1;
                if left.complete && right.complete {
                    totals.normalized += 1;
                    totals.cpp_configured_gcc_path_only += usize::from(
                        left.cpp_configured_gcc_path_only && right.cpp_configured_gcc_path_only,
                    );
                    return None;
                }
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
    counterparts: &'a [usize],
    graph_sha256: [u8;32],
    evidence: [u8;32],
    invalid: bool,
    work: usize,
    fixed_budget: FixedRoleBudget,
    fixed_roster: Option<super::fixed_environment::FixedRoleRoster>,
    fixed_totals: FixedRoleTotals,
    rustc: Option<Result<RustcFamilyComparison, &'static str>>,
}
impl<'a> FamilyComparison<'a> {
    pub(super) fn new(mut capture:BazelFamilyCommands,bazel:&'a EdgeGraph,slug:&'a EdgeGraph,counterparts:&'a [usize],
        fixed_roster: Option<super::fixed_environment::FixedRoleRoster>) -> Result<Self,&'static str> {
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
        let rustc = capture.rustc.take().map(|row| row.and_then(|capture| RustcFamilyComparison::new(capture,bazel,slug,counterparts)));
        Ok(Self {pending,totals,bazel,slug,inverse,counterparts,graph_sha256:capture.graph_sha256,evidence:capture.evidence,invalid:false,work:super::edges::MAX_INPUT_WORK,
            fixed_budget:FixedRoleBudget::default(),fixed_roster,fixed_totals:FixedRoleTotals::default(),rustc})
    }
    fn runner(&self, ordinal:usize)->bool {
        self.bazel.actions.get(ordinal).is_some_and(|row| row.owner==CARGO_RUNNER&&row.family=="Rustc"&&row.role==super::inventory::ConfigurationRole::Exec)
    }
    fn record(&mut self,ordinal:usize,family:CommandFamily,actual:Result<CommandFingerprint,&'static str>) {
        let Some((left,expected_family,expected))=self.pending.remove(&ordinal) else { self.invalid=true; return; };
        if family!=expected_family { self.invalid=true; return; }
        if family==CommandFamily::Cargo
            && self.fixed_roster.as_ref().is_some_and(|roster|roster.unresolved(ordinal))
        {
            self.fixed_totals.compare([left,ordinal],
                expected.as_ref().ok().and_then(|row|row.fixed_roles.as_deref()),
                actual.as_ref().ok().and_then(|row|row.fixed_roles.as_deref()));
        }
        let totals=&mut self.totals[family.index()];
        let reason=compare_family_words(totals,&expected,&actual);
        if family==CommandFamily::Cpp {
            if let (Ok(a),Ok(b))=(&expected,&actual)
                && let Some((left,right))=a.cpp_words.as_deref().zip(b.cpp_words.as_deref())
            {
                let same=|a:&CppWordFingerprint,b:&CppWordFingerprint| a.proved && b.proved && a==b;
                if let Some((a,b))=left.first().zip(right.first()).filter(|(a,b)|same(a,b)) {
                    totals.cpp_role_coverage[0]+=usize::from(matches!(a.role,"compiler"|"compiler_path"));
                    totals.cpp_role_coverage[1]+=usize::from(a.role=="compiler" && b.role=="compiler");
                }
                totals.cpp_role_coverage[2]+=usize::from(left.iter().zip(right).any(|(a,b)|
                    same(a,b) && matches!(a.role,"owner_repo_root"|"owner_bin_root")));
            }
        }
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
        let mut report = serde_json::json!({"scope":"paired_family_logical_argv","matched":self.totals.iter().all(|t|t.roster>0&&t.open==0),
            "release_graph_sha256":hex::encode(self.graph_sha256),"sidecar_sha256":hex::encode(self.evidence),
            "families":{"CargoBuildScriptRun":row(&self.totals[0]),"CppCompile":row(&self.totals[1])},
            "cpp_first_open_detail":self.totals[1].cpp_first_open_detail,
            "cpp_role_coverage":self.totals[1].cpp_role_coverage,
            "cpp_configured_gcc_path_only": self.totals[1].cpp_configured_gcc_path_only});
        if let Some(roster)=self.fixed_roster.take() {
            report["canonical_fixed_environment_roles"]=self.fixed_totals.report(roster.count);
        }
        if let Some(rustc) = self.rustc.take() {
            report["rustc_family_argv"] = match rustc { Ok(capture)=>capture.finish(), Err(reason)=>serde_json::json!({"matched":false,"reason":reason}) };
        }
        report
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
    fn wants_rustc_family(&self, ordinal: u32) -> bool {
        self.rustc.as_ref().is_some_and(Result::is_ok) && self.slug.actions.get(ordinal as usize).is_some_and(|row|rustc_family_index(&row.family).is_some())
    }
    fn reserve_ordered_rustc(&mut self, ordinal: u32) -> Option<FamilyRequest> {
        let capture = self.rustc.as_mut()?.as_mut().ok()?;
        let state = capture.ordered.as_mut()?;
        let (_, _, row) = capture.pending.get_mut(&(ordinal as usize))?;
        let bound = row.as_mut()?.ordered.as_mut()?.as_mut().ok()?;
        bound.reserve(&mut state.work)
    }

    fn admit_rustc_roles(&mut self, ordinal:u32, action:&ConfiguredAction, argv:&[String]) -> FamilyRustcRolePlan {
        let mut plan=FamilyRustcRolePlan::default();
        let Some(Ok(capture)) = self.rustc.as_mut() else { return plan; };
        let Some((_,_,Some(expected)))=capture.pending.get_mut(&(ordinal as usize)) else {return plan;};
        // The prefix's exact paired coordinate digest has at most six word
        // encodings and two SHA updates per offered role. Its diagnostic work
        // comes from the candidate's existing allowance, never the shadow.
        if expected.prior_prefix && !debit_role_quote(&mut capture.work,1+8*expected.roles.len()) {return plan;}
        let shadow = if expected.prior_prefix { capture.prior_prefix.as_mut().map(|prefix| &mut prefix.work) } else { None };
        let Some((scan, prior_summary))=rustc_family_word_quote_with_prefix(argv,&mut capture.work,shadow) else { return plan; };
        plan.summary=true;
        plan.prior_summary=prior_summary;
        if expected.roles.is_empty() {return plan;}
        if prior_summary && let Some(prefix) = capture.prior_prefix.as_mut() {
            plan.prior_roles = prefix.admit_roles(scan, expected.extended);
        }
        // Only attempt the independent donor proof for an offered compiler.
        plan.wrapper=debit_role_quote(&mut capture.work,16+scan);
        if let Some(retained)=primary_retained_quote(action,&mut capture.work) {
            plan.primary=debit_role_quote(&mut capture.work,retained+2*256+7*scan);
            if let (Some(Ok(bound)), Some(state)) = (&mut expected.ordered, &mut capture.ordered) {
                plan.ordered = bound.admit(&mut state.work, scan, retained);
            }
        }
        if expected.roles.iter().any(|role|role.role==1) {
            plan.reserve_compiler(&mut capture.work);
        }
        plan
    }
    fn rustc_family(
        &mut self,
        ordinal: u32,
        argv: &[String],
        observed: &[crate::runtime::aquery_receipt::FamilyRustcRole<'_>],
        mut plan: FamilyRustcRolePlan,
        paths: Option<Result<FamilyPaths<'_>, &'static str>>,
    ) {
        let Some(Ok(capture))=self.rustc.as_mut() else { return; };
        let ordinal=ordinal as usize;
        let Some((left,family,expected))=capture.pending.remove(&ordinal) else { capture.invalid=true; return; };
        plan.settle_compiler(&mut capture.work);
        let total=&mut capture.totals[family];
        total.rendered+=1;
        let Some(expected)=expected else {total.first_open.get_or_insert(([left,ordinal],"rustc_family_not_captured"));return;};
        total.captured+=1;
        for role in &expected.roles { total.offered[role.role]+=1; }
        for (count,open) in total.opened.iter_mut().zip(expected.summary.opened) { *count+=open; }
        for role in &expected.roles { if !plan.evaluated(role.role) { capture.unpaid[role.role]+=1; } }
        let mut prefix=if expected.prior_prefix {capture.prior_prefix.as_mut()} else {None};
        if let Some(prefix)=prefix.as_deref_mut() {
            prefix.observe(&plan, &expected);
        }
        if !plan.summary {total.first_open.get_or_insert(([left,ordinal],"rustc_family_work_bound"));return;}
        let mut roles=Vec::new();
        for role in observed {
            let Some(kind)=rustc_role(role.role) else {continue};
            let producer=role.producer as usize;
            let Some(producer_row)=self.slug.actions.get(producer) else {continue};
            let Ok(slot)=producer_row.outputs.binary_search_by(|path|match path {OutputPath::Bin(path)=>path.as_str().cmp(role.output.root_relative_path()),OutputPath::Other(_)=>std::cmp::Ordering::Greater}) else {continue};
            if kind < 2 {
                let Ok(packed)= (InputRef::Produced{action:producer,output:slot}).pack() else {continue};
                if !self.slug.actions[ordinal].inputs.as_ref().is_some_and(|inputs| inputs.binary_search(&packed).is_ok()) {continue;}
            } else if producer!=ordinal {continue;}
            let Some(&paired)=self.inverse.get(producer) else {continue};
            roles.push(RustcRole{position:usize::from(role.position),role:kind,producer:paired,slot});
        }
        roles.sort_unstable_by_key(|role|role.position);
        if roles.windows(2).any(|rows|rows[0].position==rows[1].position) {roles.clear();}
        let ordered = plan.ordered && matches!(paths, Some(Ok(_)));
        let Ok((actual, words)) = rustc_summary(argv, &roles, ordered) else {
            total.first_open.get_or_insert(([left, ordinal], "rustc_family_word_bound"));
            return;
        };
        if actual.words==expected.summary.words && actual.raw==expected.summary.raw {total.raw+=1;}
        let literals=actual.literal_count==expected.summary.literal_count && actual.literal==expected.summary.literal;
        if literals {
            total.literals+=1;total.literal_words+=actual.literal_count;
            if let Some(prefix)=prefix.as_deref_mut() {
                // Every admitted role is an exact generated path or one of
                // the path-bearing option forms, outside rustc_literal's
                // grammar. The omitted compiler position cannot overlap a
                // primary or wrapper role (launch end+1 versus either side).
                prefix.literals[1]+=1;
                prefix.literals[0]+=usize::from(plan.prior_summary);
            }
        }
        let mut role_equal=0;
        for role in &expected.roles {
            if roles.contains(role) {
                total.matched[role.role]+=1;role_equal+=1;
                if let Some(prefix)=prefix.as_deref_mut() {prefix.matched(left,ordinal,role,plan.prior_roles);}
            }
        }
        let complete_scope=expected.roles.is_empty() || plan.wrapper && plan.primary && plan.compiler.is_some();
        let roles_equal = complete_scope && role_equal == roles.len() && role_equal == expected.roles.len();
        let complete = match (expected.ordered, &mut capture.ordered) {
            (Some(bound), Some(state)) => state.observe(
                (self.bazel, self.slug, self.counterparts), [left, ordinal], bound, paths,
                words.map(|words| (words, argv)), &roles, roles_equal && literals,
            ),
            (None, _) => roles_equal && literals && actual.words == expected.summary.words
                && actual.opened == [0; 3] && expected.summary.opened == [0; 3],
            _ => false,
        };
        if complete {
            total.complete += 1;
        } else {
            total.first_open.get_or_insert(([left, ordinal], "rustc_family_roles_or_words_open"));
        }
    }
    fn spawn(&mut self,ordinal:u32,action:&ConfiguredAction,argv:&[String],coordinate:&dyn Fn(&AnalysisArtifact)->Option<(u32,u32)>,cargo_authority:bool) {
        if action.spawn_spec().is_none_or(|spawn|spawn.mnemonic()!=FAMILY){return;}
        let ordinal=ordinal as usize;
        let result=(|| {
            let mut raw=raw_fingerprint(argv.iter())?;
            if cargo_authority && let Ok(fields)=capture_slug_rendered_fields(ordinal,action,argv,self.slug,coordinate,&mut self.work) {
                let mut roles=None;
                let bazel=self.bazel;
                let runner=|index: usize| bazel.actions.get(index).is_some_and(|row|
                    row.owner==CARGO_RUNNER&&row.family=="Rustc"&&row.role==super::inventory::ConfigurationRole::Exec);
                let roster=self.fixed_roster.as_ref();
                let budget=&mut self.fixed_budget;
                let inverse=&self.inverse;
                let slug=self.slug;
                raw.normalized=cargo_fingerprint(&fields,Some(inverse),&runner, |fields,runfiles| {
                    let Some(roster)=roster.filter(|roster|roster.unresolved(ordinal)) else {return;};
                    let Some(spawn)=action.spawn_spec() else {return;};
                    let Some(authority)=SlugFixedTools::new(action,slug,inverse,coordinate,roster,budget) else {return;};
                    let Some(owner) = slug.actions.get(ordinal).map(|row| row.owner.as_str()) else { return; };
                    roles=project_fixed_roles(fields,owner,runfiles,
                        spawn.environment().declared_fixed().map(Some),
                        |role,artifact|authority.tool(role,artifact),
                        |root|authority.sysroot==Some(root),budget);
                });
                raw.fixed_roles=roles;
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
            let row=self.slug.actions.get(ordinal).ok_or("slug_action_coordinate")?;
            let roots=CppRoots {owner:&row.owner,outputs:&row.outputs,typed_bin:Some(view.object_output().root().path())};
            let proof=capture_slug_rendered_fields(ordinal,view.action(),&argv,self.slug,coordinate,&mut self.work)
                .map_err(issue).and_then(|fields|cpp_fingerprint(&fields,Some(&self.inverse),
                    Some([source.as_ref(),view.object_output().path(),view.dotd_output().path()]),Some(origins),roots,trace));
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
    let fingerprint=|normalized| CommandFingerprint { words:9,raw:[0;32],normalized,cpp_issue:None,cpp_words:None, fixed_roles:None };
    let mut totals=FamilyTotals::default();
    assert_eq!(compare_family_words(&mut totals,&Ok(fingerprint(Some(partial))),&Ok(fingerprint(Some(partial)))),Some("command_roles_incomplete"));
    assert_eq!(compare_family_words(&mut totals,&Ok(fingerprint(Some(left))),&Ok(fingerprint(None))),Some("command_words_differ_or_unmodeled"));
    assert_eq!((totals.raw,totals.projection_equal,totals.normalized),(2,1,0));
    assert_eq!(compare_family_words(&mut totals,&Ok(fingerprint(Some(left))),&Ok(fingerprint(Some(left)))),None);
    assert_eq!((totals.raw,totals.projection_equal,totals.normalized),(3,2,1));
}

#[test]
fn family_cpp_gcc_path_only_requires_two_absent_inputs_and_a_complete_match() {
    use FieldArtifactKind::Directory;
    use FieldArtifactKind::File;
    use FieldArtifactKind::Other;

    const GCC: &str = "/usr/bin/gcc";
    // Exercise the actual sorted membership lookup without optional word traces.
    fn proof(
        root: &str,
        tool: &str,
        declared: Option<FieldArtifactKind>,
        option: &str,
    ) -> CommandFingerprint {
        let object = format!("{root}/object.o");
        let dotd = format!("{root}/object.d");
        let file = |path: &str, producer| CapturedArtifact {
            path: path.into(),
            kind: File,
            producer,
        };
        let mut fields = CapturedSpawnFields {
            action: 0,
            primary: 1,
            argv: [tool, "-c", "source.cc", "-o", &object, "-MF", &dotd, option]
                .map(String::from)
                .into(),
            fixed: vec![],
            inputs: vec![file("source.cc", None)],
            outputs: vec![file(&dotd, Some((0, 0))), file(&object, Some((0, 1)))],
        };
        if let Some(kind) = declared {
            fields.inputs.push(CapturedArtifact {
                path: tool.into(),
                kind,
                producer: Some((1, 0)),
            });
        }
        let roots = CppRoots {
            owner: "@@//:lib",
            outputs: &[
                OutputPath::Bin("object.d".into()),
                OutputPath::Bin("object.o".into()),
            ],
            typed_bin: None,
        };
        raw_fingerprint(fields.argv.iter())
            .unwrap()
            .cpp(cpp_fingerprint(&fields, None, None, None, roots, false))
    }
    let left = "bazel-out/opt/bin";
    let right = "bazel-out/slug/bin";
    let clean = |root| proof(root, GCC, None, "-O2");
    let compare = |a, b| {
        let mut totals = FamilyTotals::default();
        let _ = compare_family_words(&mut totals, &Ok(a), &Ok(b));
        (
            totals.raw,
            totals.normalized,
            totals.cpp_configured_gcc_path_only,
        )
    };
    assert_eq!(compare(clean(left), clean(right)), (0, 1, 1));
    assert_eq!(compare(clean(left), clean(left)), (1, 1, 1));
    for kind in [File, Directory, Other] {
        let declared = || proof(left, GCC, Some(kind), "-O2");
        // An exact File still pairs as a File. A wrong kind can still match
        // lexically, but neither counts as an absent declared artifact.
        assert_eq!(compare(declared(), declared()), (1, 1, 0));
        assert_eq!(compare(declared(), clean(left)).2, 0);
        assert_eq!(compare(clean(left), declared()).2, 0);
    }
    for tool in ["/opt/bin/gcc", "usr/bin/gcc"] {
        let other = || proof(left, tool, None, "-O2");
        assert_eq!(compare(other(), other()), (1, 1, 0));
    }
    let malformed = || proof(left, "/usr/../bin/gcc", None, "-O2");
    assert_eq!(compare(malformed(), malformed()), (1, 0, 0));
    let incomplete = || proof(left, GCC, None, "-Iundeclared/headers");
    assert_eq!(compare(incomplete(), incomplete()), (1, 0, 0));
    assert_eq!(
        compare(clean(left), proof(left, GCC, None, "-O3")),
        (0, 0, 0)
    );
}

#[test]
fn family_cpp_directory_roles_require_exact_origin_and_declared_tree() {
    check_cpp_owner_include_roots();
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
            Some(["pkg/source.cc",&object,&dotd]),Some(&origins),None,true);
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

// Optional compact Rustc cohort. The previous Cargo/C++ receipt remains independent.
const RUSTC_FAMILY_SCOPE: &str = "bazel_rustc_family_logical_words";
const RUSTC_FAMILY_REFUSAL: &str = "rustc_family_capture_unavailable";
const RUSTC_ROLE_NAMES: [&str; 8] = ["wrapper", "compiler", "wrapper_output", "emit_link", "emit_metadata", "emit_dep_info", "primary_out_dir", "primary_bin_remap"];
fn rustc_family_index(name: &str) -> Option<usize> {
    match name { "Rustc" => Some(0), "RustcMetadata" => Some(1), _ => None }
}
fn rustc_sha(value: &str) -> Result<[u8; 32], &'static str> {
    if value.len() != 64 || !value.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) { return Err(RUSTC_FAMILY_REFUSAL); }
    let mut digest = [0; 32];
    hex::decode_to_slice(value, &mut digest).map_err(|_| RUSTC_FAMILY_REFUSAL)?;
    Ok(digest)
}
fn rustc_role(name: &str) -> Option<usize> { RUSTC_ROLE_NAMES.iter().position(|candidate| *candidate == name) }
fn rustc_role_word(role: usize, path: &str) -> Option<String> {
    Some(match role {
        0 | 1 | 2 => path.to_owned(),
        3 => format!("--emit=link={path}"),
        4 => format!("--emit=metadata={path}"),
        5 => format!("--emit=dep-info={path}"),
        6 => format!("--out-dir={}", path.rsplit_once('/')?.0),
        7 => {
            let mut parts = path.splitn(4, '/');
            let (Some("bazel-out"), Some(config), Some("bin"), Some(_)) = (parts.next(), parts.next(), parts.next(), parts.next()) else { return None };
            format!("--remap-path-prefix=bazel-out/{config}/bin/=")
        }
        _ => return None,
    })
}
fn rustc_literal(word: &str) -> bool {
    if matches!(word, "--" | "--test" | "--crate-name" | "--crate-type" | "--edition" | "--cfg" | "--emit" | "-O" | "-g" |
        "--emit=link" | "--emit=metadata" | "--color=never" | "--color=always" | "--error-format=json" | "--error-format=human") { return true; }
    let value = ["--crate-name=", "--crate-type=", "--edition=", "--color=", "--error-format=", "--cap-lints=",
        "--codegen=opt-level=", "--codegen=debuginfo=", "--codegen=metadata=", "--codegen=extra-filename=", "--codegen=panic=",
        "-Copt-level=", "-Cdebuginfo=", "-Cmetadata=", "-Cextra-filename="].into_iter().find_map(|prefix| word.strip_prefix(prefix))
        .or_else(|| word.strip_prefix("--cfg=feature=\"").and_then(|value| value.strip_suffix('"')));
    value.is_some_and(|value| !value.is_empty() && !matches!(value, "." | "..")
        && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'+' | b'.' | b'-')))
}
struct RustcFamilyWire {
    version: u8, scope: String, release_graph_sha256: String, roster: std::collections::BTreeMap<String, usize>,
    all: Vec<(u32, String)>, actions: Vec<RustcRawRow>, cohorts: Vec<(usize, usize, String)>,
}
type RustcRawRow = (u32, String, String, String, String, bool, (usize, String, usize, String, [usize; 3]), Vec<(usize, String, u32, String)>);
#[derive(Clone)]
struct RustcSummary { words: usize, raw: [u8; 32], literal_count: usize, literal: [u8; 32], opened: [usize; 3] }
#[derive(Clone, Copy, Eq, PartialEq)]
struct RustcRole { position: usize, role: usize, producer: usize, slot: usize }
struct RustcFingerprint {
    summary: RustcSummary,
    roles: Vec<RustcRole>,
    prior_prefix: bool,
    extended: bool,
    ordered: Option<Result<ordered::Bound, &'static str>>,
}
struct RustcFamilyCapture {
    all: std::collections::BTreeMap<u32, usize>, raw: std::collections::BTreeMap<u32, RustcRawRow>,
    bound: std::collections::BTreeMap<usize, (usize, Option<RustcFingerprint>)>, roster: [usize; 2],
    evidence: [u8; 32], invalid: bool,
    prefix_requested: bool, prior_prefix: Option<Vec<u32>>,
    remaining_roles: usize,
    requests: std::collections::BTreeMap<u32, ordered::Request>,
    ordered: Option<ordered::Totals>,
}
impl RustcFamilyCapture {
    fn read(bytes: &[u8], graph: &[u8; 32]) -> Result<Self, &'static str> {
        use sha2::{Digest, Sha256};
        if bytes.is_empty() || bytes.len() > MAX_FIELD_BYTES { return Err(RUSTC_FAMILY_REFUSAL); }
        let mut value:serde_json::Value=serde_json::from_slice(bytes).map_err(|_|RUSTC_FAMILY_REFUSAL)?;
        let fields=value.as_object().map(|row|row.len()).ok_or(RUSTC_FAMILY_REFUSAL)?;
        if !matches!(fields,7..=9) || serde_json::to_vec(&value).map_err(|_|RUSTC_FAMILY_REFUSAL)?!=bytes {return Err(RUSTC_FAMILY_REFUSAL);}
        let prefix_requested = fields >= 8;
        let ordered = if fields == 9 {
            Some(std::mem::take(value.get_mut("ordered").ok_or(RUSTC_FAMILY_REFUSAL)?))
        } else {
            None
        };
        let prior_prefix:Option<Vec<u32>>=if prefix_requested {
            let prefix=value.get("prior_prefix").ok_or(RUSTC_FAMILY_REFUSAL)?;
            if !prefix.is_null() && !prefix.as_array().is_some_and(|ids|(1..=127).contains(&ids.len())) {return Err(RUSTC_FAMILY_REFUSAL);}
            serde_json::from_value(std::mem::take(&mut value["prior_prefix"])).map_err(|_|RUSTC_FAMILY_REFUSAL)?
        } else { None };
        let row=RustcFamilyWire {
            version:serde_json::from_value(std::mem::take(&mut value["version"])).map_err(|_|RUSTC_FAMILY_REFUSAL)?,
            scope:serde_json::from_value(std::mem::take(&mut value["scope"])).map_err(|_|RUSTC_FAMILY_REFUSAL)?,
            release_graph_sha256:serde_json::from_value(std::mem::take(&mut value["release_graph_sha256"])).map_err(|_|RUSTC_FAMILY_REFUSAL)?,
            roster:serde_json::from_value(std::mem::take(&mut value["roster"])).map_err(|_|RUSTC_FAMILY_REFUSAL)?,
            all:serde_json::from_value(std::mem::take(&mut value["all"])).map_err(|_|RUSTC_FAMILY_REFUSAL)?,
            actions:serde_json::from_value(std::mem::take(&mut value["actions"])).map_err(|_|RUSTC_FAMILY_REFUSAL)?,
            cohorts:serde_json::from_value(std::mem::take(&mut value["cohorts"])).map_err(|_|RUSTC_FAMILY_REFUSAL)?,
        };
        if usize::from(row.version) != fields - 6 {return Err(RUSTC_FAMILY_REFUSAL);}
        if row.scope != RUSTC_FAMILY_SCOPE || rustc_sha(&row.release_graph_sha256)? != *graph || row.roster.len() != 2
            || row.all.is_empty() || row.all.len() > 8192 || row.actions.len() > row.all.len() || row.cohorts.len() > 32 { return Err(RUSTC_FAMILY_REFUSAL); }
        let mut census = [0usize; 2];
        let mut all = std::collections::BTreeMap::new();
        let mut prior = 0;
        for (primary, family) in row.all {
            let kind = rustc_family_index(&family).ok_or(RUSTC_FAMILY_REFUSAL)?;
            if primary <= prior { return Err(RUSTC_FAMILY_REFUSAL); }
            prior = primary;
            census[kind] += 1;
            all.insert(primary, kind);
        }
        if row.roster.get("Rustc") != Some(&census[0]) || row.roster.get("RustcMetadata") != Some(&census[1]) { return Err(RUSTC_FAMILY_REFUSAL); }
        let mut inspected = 0usize;
        let mut captured = 0usize;
        let prefix_len=prior_prefix.as_ref().map_or(0,Vec::len);
        if prior_prefix.is_some() && !(1..=127).contains(&prefix_len){return Err(RUSTC_FAMILY_REFUSAL);}
        let mut prefix_count=0usize;
        for (count, admitted, digest) in row.cohorts {
            if count == 0 || admitted != 0 && (count > 64 || admitted != count || rustc_sha(&digest).is_err())
                || admitted == 0 && !matches!(digest.as_str(), "owner_bound" | "work_bound" | "cohort_refused" | "query_refused") { return Err(RUSTC_FAMILY_REFUSAL); }
            inspected = inspected.checked_add(count).ok_or(RUSTC_FAMILY_REFUSAL)?;
            captured = captured.checked_add(admitted).ok_or(RUSTC_FAMILY_REFUSAL)?;
            if prefix_count<prefix_len {
                if admitted==0 {return Err(RUSTC_FAMILY_REFUSAL);}
                prefix_count=prefix_count.checked_add(admitted).ok_or(RUSTC_FAMILY_REFUSAL)?;
            }
        }
        if prefix_count!=prefix_len {return Err(RUSTC_FAMILY_REFUSAL);}
        if inspected > all.len() || captured != row.actions.len() { return Err(RUSTC_FAMILY_REFUSAL); }
        let mut raw = std::collections::BTreeMap::new();
        let mut remaining_roles = 0;
        prior = 0;
        for action in row.actions {
            let (words, _, literals, _, opened) = &action.6;
            if action.0 <= prior || all.get(&action.0).copied() != rustc_family_index(&action.1) || !all.contains_key(&action.0)
                || !(1..=4096).contains(words) || *literals > *words || opened.iter().any(|n| n > words)
                || action.7.len() > 8 || *literals + opened.iter().sum::<usize>() + action.7.len() != *words
                || action.2.is_empty() || action.2.len() > 128 || !action.2.is_ascii() { return Err(RUSTC_FAMILY_REFUSAL); }
            for digest in [&action.3, &action.4, &action.6.1, &action.6.3] { rustc_sha(digest)?; }
            let mut positions = None;
            let mut roles = [false; 8];
            for (position, name, artifact, digest) in &action.7 {
                let role = rustc_role(name).ok_or(RUSTC_FAMILY_REFUSAL)?;
                if *position >= *words || positions.is_some_and(|prior| prior >= *position) || roles[role] || *artifact == 0
                    || (role == 0) != (*position == 0) || role >= 2 && *artifact != action.0 { return Err(RUSTC_FAMILY_REFUSAL); }
                positions = Some(*position); roles[role] = true; rustc_sha(digest)?;
            }
            prior = action.0;
            remaining_roles += action.7.len();
            raw.insert(action.0, action);
        }
        if prior_prefix.as_ref().is_some_and(|ids|ids.windows(2).any(|w|w[0]>=w[1]) || ids.iter().any(|id|!raw.contains_key(id))) {return Err(RUSTC_FAMILY_REFUSAL);}
        let requests = ordered.map(|value| ordered::read(value, &raw)).transpose()?;
        let ordered = requests.as_ref().map(|rows| ordered::Totals::new(rows.len()));
        Ok(Self { all, raw, bound: Default::default(), roster: census, evidence: Sha256::digest(bytes).into(),
            invalid: false, prefix_requested, prior_prefix, remaining_roles, requests: requests.unwrap_or_default(), ordered })
    }
    fn bind(&mut self, primary: u32, ordinal: usize, family: usize, key: &str, config: &str, rule: &str, discovers: bool,
            mut resolve: impl FnMut(u32, usize) -> Option<(usize, usize, String)>) -> Result<(), &'static str> {
        use sha2::{Digest, Sha256};
        if self.all.remove(&primary) != Some(family) { return Err(RUSTC_FAMILY_REFUSAL); }
        let fingerprint = self.raw.remove(&primary).map(|row| {
            if row.2 != rule || row.3 != config || row.4 != key || row.5 != discovers { return Err(RUSTC_FAMILY_REFUSAL); }
            self.remaining_roles -= row.7.len();
            let mut roles = Vec::new();
            for (position, name, artifact, digest) in row.7 {
                let role = rustc_role(&name).ok_or(RUSTC_FAMILY_REFUSAL)?;
                let (producer, slot, path) = resolve(artifact, role).ok_or(RUSTC_FAMILY_REFUSAL)?;
                let word = rustc_role_word(role, &path).ok_or(RUSTC_FAMILY_REFUSAL)?;
                let actual: [u8; 32] = Sha256::digest(word.as_bytes()).into();
                if actual != rustc_sha(&digest)? { return Err(RUSTC_FAMILY_REFUSAL); }
                roles.push(RustcRole { position, role, producer, slot });
            }
            let prior_prefix=self.prior_prefix.as_ref().is_some_and(|ids|ids.binary_search(&primary).is_ok());
            Ok(RustcFingerprint { summary: RustcSummary { words: row.6.0, raw: rustc_sha(&row.6.1)?, literal_count: row.6.2, literal: rustc_sha(&row.6.3)?, opened: row.6.4 }, roles, prior_prefix, extended: false, ordered: None })
        }).transpose()?;
        if self.bound.insert(ordinal, (family, fingerprint)).is_some() { return Err(RUSTC_FAMILY_REFUSAL); }
        Ok(())
    }
}
#[derive(Default)]
struct RustcFamilyTotals {
    roster: usize, captured: usize, rendered: usize, raw: usize, literals: usize, literal_words: usize,
    offered: [usize; 8], matched: [usize; 8], opened: [usize; 3], complete: usize,
    first_open: Option<([usize; 2], &'static str)>,
}
// Simulate the old bounded role schedule for the authenticated prefix only.
// Each observed role is proved once. The old set's exact paired coordinates
// are hashed while checking the candidate's actual matching roles.
struct RustcPriorPrefix {
    count:usize, ids:[u8;32], work:usize, rows:usize, prior_summary:usize, prior_roles:usize, incomplete:usize,
    literals:[usize;2],
    old:[usize;8], new:[usize;8], old_hash:sha2::Sha256, new_hash:sha2::Sha256,
}
impl RustcPriorPrefix {
    // The original wrapper parser stopped at the 33rd argument File.
    // Those rows paid for the summary but offered no roles. Keep the old
    // schedule and digest intact while the new stream pays for and records
    // each added role. The validated prefix determines the old limit.
    fn admit_roles(&mut self, scan: usize, extended: bool) -> bool {
        !extended && debit_role_quote(&mut self.work, 4096 + 2 * 256 + 2 * 4096 + 16 + 7 * scan)
    }

    fn observe(&mut self, plan: &FamilyRustcRolePlan, expected: &RustcFingerprint) {
        self.rows += 1;
        self.prior_summary += usize::from(plan.prior_summary);
        self.prior_roles += usize::from(plan.prior_roles);
        if !plan.summary
            || expected.extended && !matches!(&expected.ordered, Some(Ok(_)))
            || plan.prior_roles
                && expected
                    .roles
                    .iter()
                    .any(|r| r.role != 1 && !plan.evaluated(r.role))
        {
            self.incomplete += 1;
        }
    }

    fn new(ids:&[u32])->Self {
        use sha2::{Digest,Sha256};
        let mut ident=Sha256::new();ident.update(b"slug.stage103.rustc-role-prefix\0v1");
        ident.update((ids.len() as u32).to_be_bytes());for id in ids {ident.update(id.to_be_bytes());}
        let mut hash=Sha256::new();hash.update(b"slug.stage103.rustc-role-membership\0v1");
        Self { count:ids.len(), ids:ident.finalize().into(), work:super::edges::MAX_INPUT_WORK, rows:0,
            prior_summary:0,prior_roles:0,incomplete:0,literals:[0;2],old:[0;8],new:[0;8],old_hash:hash.clone(),new_hash:hash }
    }
    fn matched(&mut self,left:usize,right:usize,role:&RustcRole,old:bool) {
        use sha2::Digest;
        // The original 127-action projection had no compiler offers. Keep
        // both membership streams in that domain. Family totals include them.
        if role.role == 1 {
            return;
        }
        self.new[role.role]+=1;
        if old {self.old[role.role]+=1;}
        let mut key=[0;24];
        for (slot,value) in key.chunks_exact_mut(4).zip([left,right,role.position,role.role,role.producer,role.slot]) {
            slot.copy_from_slice(&(value as u32).to_be_bytes());
        }
        self.new_hash.update(key);
        if old {self.old_hash.update(key);}
    }
    fn finish(self)->serde_json::Value {
        use sha2::Digest;
        let preserved=self.rows==self.count && self.incomplete==0 && self.old.iter().any(|n|*n>0);
        serde_json::json!({"authenticated":true,"preserved":preserved,"rows":[self.count,self.rows,self.prior_summary,self.prior_roles,self.incomplete],
            "primary_sha256":hex::encode(self.ids),"old_roles":self.old,"new_roles":self.new,"literal_rows":self.literals,
            "membership_sha256":[hex::encode(self.old_hash.finalize()),hex::encode(self.new_hash.finalize())],"shadow_work_left":self.work})
    }
}
struct RustcFamilyComparison {
    pending: std::collections::BTreeMap<usize, (usize, usize, Option<RustcFingerprint>)>,
    totals: [RustcFamilyTotals; 2], evidence: [u8; 32], work: usize, invalid: bool,
    prefix_requested:bool, prior_prefix:Option<RustcPriorPrefix>, unpaid:[usize;8],
    ordered: Option<ordered::Totals>,
}
impl RustcFamilyComparison {
    fn new(capture: RustcFamilyCapture, bazel: &EdgeGraph, slug: &EdgeGraph, counterparts: &[usize]) -> Result<Self, &'static str> {
        if capture.invalid || !capture.all.is_empty() || !capture.raw.is_empty() || !capture.requests.is_empty() || capture.remaining_roles != 0 || capture.bound.len() != capture.roster.iter().sum::<usize>() { return Err(RUSTC_FAMILY_REFUSAL); }
        let mut totals = [RustcFamilyTotals::default(), RustcFamilyTotals::default()];
        let mut pending = std::collections::BTreeMap::new();
        let mut bound = capture.bound;
        for (left, &right) in counterparts.iter().enumerate() {
            let Some(family) = rustc_family_index(&bazel.actions[left].family) else { continue };
            if rustc_family_index(&slug.actions[right].family) != Some(family) { return Err(RUSTC_FAMILY_REFUSAL); }
            let (kind, fingerprint) = bound.remove(&left).ok_or(RUSTC_FAMILY_REFUSAL)?;
            if kind != family || pending.insert(right, (left, family, fingerprint)).is_some() { return Err(RUSTC_FAMILY_REFUSAL); }
            totals[family].roster += 1;
        }
        if !bound.is_empty() || [totals[0].roster, totals[1].roster] != capture.roster { return Err(RUSTC_FAMILY_REFUSAL); }
        let prefix_work=capture.prior_prefix.as_ref().map_or(0,|ids|1+ids.len());
        let prior_prefix=capture.prior_prefix.as_deref().map(RustcPriorPrefix::new);
        Ok(Self { pending, totals, evidence: capture.evidence, work: super::edges::MAX_INPUT_WORK-prefix_work, invalid: false,
            prefix_requested:capture.prefix_requested,prior_prefix,unpaid:[0;8],ordered:capture.ordered })
    }
    fn finish(mut self) -> serde_json::Value {
        if self.invalid { return serde_json::json!({"matched":false,"reason":"rustc_family_roster"}); }
        for (right, (left, family, fingerprint)) in self.pending {
            let total = &mut self.totals[family];
            total.first_open.get_or_insert(([left, right], "rustc_family_not_rendered"));
            if let Some(fingerprint)=fingerprint {
                total.captured += 1;
                for role in &fingerprint.roles {total.offered[role.role]+=1;self.unpaid[role.role]+=1;}
                for (count,open) in total.opened.iter_mut().zip(fingerprint.summary.opened) {*count+=open;}
            }
        }
        let row=|total:&RustcFamilyTotals| serde_json::json!({"roster":total.roster,"captured":total.captured,"rendered":total.rendered,
            "raw_exact":total.raw,"literal_projection_equal":total.literals,"literal_words":total.literal_words,
            "role_offered":total.offered,"role_matched":total.matched,"bazel_open_words":total.opened,
            "complete":total.complete,"open":total.roster-total.complete,"first_open":total.first_open});
        let mut report=serde_json::json!({"scope":"paired_rustc_family_logical_words","matched":self.totals.iter().all(|t| t.complete==t.roster),
            "sidecar_sha256":hex::encode(self.evidence),"role_names":RUSTC_ROLE_NAMES,
            "families":{"Rustc":row(&self.totals[0]),"RustcMetadata":row(&self.totals[1])}});
        if let Some(ordered) = self.ordered {
            report["role_work_left"] = serde_json::json!(self.work);
            report["ordered"] = ordered.finish();
        }
        if self.prefix_requested {
            report["prior_prefix_roles"]=self.prior_prefix.map(RustcPriorPrefix::finish).unwrap_or_else(||serde_json::json!({"authenticated":false,"reason":"prefix_unavailable"}));
            report["role_unpaid"]=serde_json::json!(self.unpaid);
        }
        report
    }
}
/// Admit the actual bounded argv before any optional producer/primary scan.
/// Pay one word encounter plus both possible length-framed SHA writes. The
/// resulting scan quote also covers every byte a typed position match can read.
fn debit_role_quote(work:&mut usize,quote:usize)->bool {
    if let Some(left)=work.checked_sub(quote) {*work=left;true} else {false}
}

// The existing primary writer caps its retained segment+call walk at 4096.
// Read each borrowed segment's actual constant-time call count once, charging
// this preflight, then purchase exactly that same later traversal.
fn primary_retained_quote(action:&ConfiguredAction,work:&mut usize)->Option<usize> {
    use slug_build_api_v2::RetainedCommandLineSegment;
    let segments=action.spawn_spec()?.command_line().segments();
    let mut retained=segments.len();
    if retained>4096{return None;}
    for segment in segments {
        if !debit_role_quote(work,1){return None;}
        if let RetainedCommandLineSegment::ArgsSnapshot(snapshot)=segment {
            retained=retained.checked_add(snapshot.recipe().calls().len())?;
            if retained>4096{return None;}
        }
    }
    Some(retained)
}

#[cfg(test)]
fn rustc_family_word_quote(argv: &[String], work: &mut usize) -> Option<usize> {
    rustc_family_word_quote_with_prefix(argv,work,None).map(|(scan,_)|scan)
}
fn rustc_family_word_quote_with_prefix(argv: &[String], work: &mut usize, mut shadow: Option<&mut usize>) -> Option<(usize,bool)> {
    if !(1..=4096).contains(&argv.len()) { return None; }
    let mut bytes = 0usize;
    let mut scan = 0usize;
    let mut prior_paid=shadow.is_some();
    for word in argv {
        let framed = word.len().checked_add(4)?;
        bytes = bytes.checked_add(framed)?;
        if bytes > 4 << 20 { return None; }
        let quote=1+2*framed.div_ceil(256);
        *work = work.checked_sub(quote)?;
        if prior_paid {prior_paid=shadow.as_deref_mut().is_some_and(|old|debit_role_quote(old,quote));}
        scan = scan.checked_add(1 + framed.div_ceil(64))?;
    }
    Some((scan,prior_paid))
}
fn rustc_summary(
    argv: &[String],
    roles: &[RustcRole],
    ordered: bool,
) -> Result<(RustcSummary, Option<LogicalWords>), &'static str> {
    use sha2::Digest;
    use sha2::Sha256;

    let mut literal = Sha256::new();
    literal.update(b"slug.stage103.rustc-family-literals\0v1");
    let mut literal_count = 0;
    let mut opened = [0; 3];
    let (raw, words) = LogicalWords::summarize(argv, ordered, false, |position, word| {
        if roles.iter().any(|row| row.position == position) {
            return;
        }
        if rustc_literal(word) {
            literal.update((position as u32).to_be_bytes());
            literal.update((word.len() as u32).to_be_bytes());
            literal.update(word.as_bytes());
            literal_count += 1;
        } else if word.starts_with("--extern=") {
            opened[0] += 1;
        } else if word.starts_with("-Ldependency=") {
            opened[1] += 1;
        } else {
            opened[2] += 1;
        }
    })?;
    let summary = RustcSummary {
        words: argv.len(),
        raw,
        literal_count,
        literal: literal.finalize().into(),
        opened,
    };
    Ok((summary, words))
}

#[test]
fn rustc_family_protects_declared_path_depth_before_ordered_work() {
    let roles = 1159;
    let work = super::edges::MAX_INPUT_WORK;
    assert!(roles * super::inventory::MAX_PATH_BYTES.div_ceil(2) > work);
    assert_eq!(ordered_allowance(work, roles, 12), work - roles * 12);
    assert_eq!(ordered_allowance(roles * 12 + 1, roles, 12), 1);
    assert_eq!(ordered_allowance(roles * 12, roles, 12), 0);
    assert_eq!(ordered_allowance(roles * 12 - 1, roles, 12), 0);
    assert_eq!(ordered_allowance(work, 0, 12), work);
    assert_eq!(ordered_allowance(work, usize::MAX, 12), 0);
}

#[test]
fn rustc_family_compiler_reserves_two_windows_and_charges_partial_attempts() {
    let mut short = 2 * 4096 - 1;
    let mut plan = FamilyRustcRolePlan::default();
    plan.reserve_compiler(&mut short);
    assert!(!plan.evaluated(1));
    assert_eq!(short, 8191);

    let mut work = 2 * 4096;
    plan.reserve_compiler(&mut work);
    assert_eq!(plan.compiler, Some([4096; 2]));
    assert_eq!(work, 0);
    // A failed admission never enters launch. A later attempt may use the
    // remaining visits, but cannot borrow across the two local limits.
    let [admit, launch] = plan.compiler.as_mut().unwrap();
    assert!(debit_role_quote(admit, 300));
    assert!(!debit_role_quote(admit, 3797));
    assert_eq!((*admit, *launch), (3796, 4096));
    plan.settle_compiler(&mut work);
    assert_eq!(work, 8192 - 300);
    plan.settle_compiler(&mut work);
    assert_eq!(work, 8192 - 300);
    assert!(plan.evaluated(1));
}

#[test]
fn rustc_family_long_args_preserve_the_old_role_schedule_and_digest() {
    let wrapper = RustcRole { position: 0, role: 0, producer: 7, slot: 0 };
    let mut baseline = RustcPriorPrefix::new(&[1, 2]);
    let mut candidate = RustcPriorPrefix::new(&[1, 2]);
    let before = candidate.work;
    assert!(!candidate.admit_roles(2000, true));
    assert_eq!(candidate.work, before);
    candidate.matched(3, 4, &wrapper, false);
    for prefix in [&mut baseline, &mut candidate] {
        assert!(prefix.admit_roles(128, false));
        prefix.matched(5, 6, &wrapper, true);
    }
    assert_eq!(baseline.work, candidate.work);
    assert!(candidate.work < before);
    let prior = baseline.finish();
    let next = candidate.finish();
    assert_eq!(prior["membership_sha256"][0], next["membership_sha256"][0]);
    assert_ne!(next["membership_sha256"][0], next["membership_sha256"][1]);
    assert_eq!(next["old_roles"][0], 1);
    assert_eq!(next["new_roles"][0], 2);
}

#[test]
fn rustc_family_compact_literal_and_exact_role_controls() {
    use sha2::{Digest, Sha256};
    let words = ["wrapper", "--edition=2024", "--extern=x=foreign/obj", "-Ldependency=foreign/lib", "unknown/path"]
        .into_iter().map(str::to_owned).collect::<Vec<_>>();
    let roles = [RustcRole{position:0,role:0,producer:2,slot:0}];
    let (actual, plain) = rustc_summary(&words, &roles, false).unwrap();
    assert!(plain.is_none());
    let (both, ordered) = rustc_summary(&words, &roles, true).unwrap();
    let ordered = ordered.unwrap();
    assert_eq!(both.raw, actual.raw);
    assert_eq!(both.literal, actual.literal);
    assert_eq!(both.opened, actual.opened);
    assert_eq!(ordered.raw_sha256, actual.raw);
    assert!(ordered.grammar.is_none());
    let grammar = |i| crate::runtime::aquery_receipt::rustc_wrapper::rendered_word_grammar(&words, i);
    assert_eq!(
        [0, 1, 2, 3, 4].map(grammar),
        ["literal", "other_option", "extern", "dependency_search", "path_word"]
    );
    let hashes: Vec<[u8; 32]> = words
        .iter()
        .map(|word| Sha256::digest(word.as_bytes()).into())
        .collect();
    assert_eq!(ordered.hashes, hashes);
    for enabled in [false, true] {
        assert!(rustc_summary(&["bad\0word".into()], &[], enabled).is_err());
        assert!(rustc_summary(&[], &[], enabled).is_err());
    }
    let mut work=1024;
    let scan=rustc_family_word_quote(&words,&mut work).unwrap();
    let used=1024-work;
    assert!(scan>=words.len());
    let mut exact=used;
    assert_eq!(rustc_family_word_quote(&words,&mut exact),Some(scan));
    assert_eq!(exact,0);
    let mut short=used-1;
    assert_eq!(rustc_family_word_quote(&words,&mut short),None);
    assert!(short<used-1);
    assert_eq!(rustc_family_word_quote(&vec![String::new();4097],&mut 1024),None);
    let mut exact=used;let mut prior=used;
    assert_eq!(rustc_family_word_quote_with_prefix(&words,&mut exact,Some(&mut prior)),Some((scan,true)));
    assert_eq!((exact,prior),(0,0));
    let mut exact=used;let mut prior=used-1;
    assert_eq!(rustc_family_word_quote_with_prefix(&words,&mut exact,Some(&mut prior)),Some((scan,false)));
    assert!(prior<used-1);
    // The old blanket donor quote starves late role rows when the capture
    // grows. Returning unused donor visits keeps later roles affordable
    // even when every row offers the compiler.
    let argv=vec!["--extern=crate=some/actual/path".to_owned();128];
    let mut old_work=super::edges::MAX_INPUT_WORK;let mut new_work=old_work;
    let mut old_rows=0;let mut new_rows=0;
    for _ in 0..191 {
        if let Some(scan)=rustc_family_word_quote(&argv,&mut old_work) {
            old_rows+=usize::from(debit_role_quote(&mut old_work,4096+512+8192+16+7*scan));
        }
        let scan=rustc_family_word_quote(&argv,&mut new_work).unwrap();
        assert!(debit_role_quote(&mut new_work,16+scan));
        assert!(debit_role_quote(&mut new_work,128+512+7*scan));
        let mut plan = FamilyRustcRolePlan::default();
        plan.reserve_compiler(&mut new_work);
        let [admit, launch] = plan.compiler.as_mut().unwrap();
        assert!(debit_role_quote(admit, 512));
        assert!(debit_role_quote(launch, 128));
        plan.settle_compiler(&mut new_work);
        new_rows+=1;
    }
    assert!(old_rows<191);assert_eq!(new_rows,191);
    let plan=FamilyRustcRolePlan {summary:true,wrapper:true,primary:true,..Default::default()};
    assert!(plan.evaluated(0)&&plan.evaluated(3)&&plan.evaluated(6));assert!(!plan.evaluated(1));
    let mut prefix=RustcPriorPrefix::new(&[1]);prefix.rows=1;prefix.prior_roles=1;prefix.prior_summary=1;
    prefix.matched(2,3,&roles[0],true);
    let compiler = RustcRole { position: 4, role: 1, producer: 7, slot: 0 };
    prefix.matched(2, 3, &compiler, true);
    assert_eq!(prefix.old, [1, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(prefix.new, prefix.old);
    let result=prefix.finish();assert_eq!(result["preserved"],true);
    assert_eq!(result["membership_sha256"][0],result["membership_sha256"][1]);
    let mut incomplete=RustcPriorPrefix::new(&[1]);incomplete.rows=1;incomplete.incomplete=1;
    incomplete.matched(2,3,&roles[0],true);assert_eq!(incomplete.finish()["preserved"],false);
    let mut foreign=RustcPriorPrefix::new(&[1]);foreign.rows=1;
    foreign.matched(2,4,&roles[0],true);assert_ne!(foreign.finish()["membership_sha256"][0],result["membership_sha256"][0]);
    assert_eq!(actual.literal_count,1);
    assert_eq!(actual.opened,[1,1,1]);
    let mut literal = Sha256::new(); literal.update(b"slug.stage103.rustc-family-literals\0v1");
    literal.update(1u32.to_be_bytes()); literal.update(14u32.to_be_bytes()); literal.update(b"--edition=2024");
    let expected: [u8;32]=literal.finalize().into(); assert_eq!(actual.literal,expected);
    let graph = [7u8;32];
    let raw = serde_json::json!({"version":1,"scope":RUSTC_FAMILY_SCOPE,"release_graph_sha256":hex::encode(graph),
        "roster":{"Rustc":1,"RustcMetadata":1},"all":[[1,"Rustc"],[3,"RustcMetadata"]],
        "actions":[[1,"Rustc","rust_library",hex::encode(graph),hex::encode(graph),false,
            [actual.words,hex::encode(actual.raw),actual.literal_count,hex::encode(actual.literal),actual.opened],
            [[0,"wrapper",2,hex::encode(Sha256::digest(b"wrapper"))]]]],"cohorts":[[2,0,"cohort_refused"]]});
    let mut raw=raw; let digest=hex::encode(graph);
    assert!(RustcFamilyCapture::read(&serde_json::to_vec(&raw).unwrap(),&graph).is_err());
    raw["cohorts"]=serde_json::json!([[1,1,digest],[1,0,"cohort_refused"]]);
    let mut one_family=raw.clone();
    one_family["roster"]["RustcMetadata"]=serde_json::json!(0);
    assert!(RustcFamilyCapture::read(&serde_json::to_vec(&one_family).unwrap(),&graph).is_err());
    one_family["all"]=serde_json::json!([[1,"Rustc"]]);
    one_family["cohorts"]=serde_json::json!([[1,1,digest]]);
    let single=RustcFamilyCapture::read(&serde_json::to_vec(&one_family).unwrap(),&graph).unwrap();
    assert_eq!(single.roster,[1,0]);
    let mut foreign=one_family.clone();
    foreign["all"]=serde_json::json!([[1,"Other"]]);
    assert!(RustcFamilyCapture::read(&serde_json::to_vec(&foreign).unwrap(),&graph).is_err());
    one_family["roster"]["Rustc"]=serde_json::json!(0);
    for name in ["all","actions","cohorts"] {one_family[name]=serde_json::json!([]);}
    assert!(RustcFamilyCapture::read(&serde_json::to_vec(&one_family).unwrap(),&graph).is_err());
    let mut prefix_wire=raw.clone();prefix_wire["version"]=serde_json::json!(2);prefix_wire["prior_prefix"]=serde_json::json!([1]);
    let mut scoped=RustcFamilyCapture::read(&serde_json::to_vec(&prefix_wire).unwrap(),&graph).unwrap();
    scoped.bind(1,0,0,&digest,&digest,"rust_library",false,|_,_|Some((2,0,"wrapper".into()))).unwrap();
    assert!(scoped.bound[&0].1.as_ref().unwrap().prior_prefix);
    let row = scoped.bound.get_mut(&0).unwrap().1.as_mut().unwrap();
    row.extended = true;
    row.ordered = Some(Err("failed long argument binding"));
    let mut failed = RustcPriorPrefix::new(&[1, 2]);
    failed.rows = 1;
    failed.matched(2, 3, &roles[0], true);
    failed.observe(&plan, row);
    assert_eq!(failed.incomplete, 1);
    assert_eq!(failed.finish()["preserved"], false);
    for invalid in [serde_json::json!([3]),serde_json::json!([1,1]),serde_json::json!([])] {
        prefix_wire["prior_prefix"]=invalid;
        assert!(RustcFamilyCapture::read(&serde_json::to_vec(&prefix_wire).unwrap(),&graph).is_err());
    }
    let mut capture=RustcFamilyCapture::read(&serde_json::to_vec(&raw).unwrap(),&graph).unwrap();
    assert!(capture.bind(1,0,0,&digest,&digest,"rust_library",false,|_,_|Some((2,0,"foreign".into()))).is_err());
    let mut capture=RustcFamilyCapture::read(&serde_json::to_vec(&raw).unwrap(),&graph).unwrap();
    capture.bind(1,0,0,&digest,&digest,"rust_library",false,|id,role|{assert_eq!((id,role),(2,0));Some((2,0,"wrapper".into()))}).unwrap();
    assert!(capture.bind(3,1,1,&digest,&digest,"rust_library",false,|_,_|panic!("missing capture should not bind roles")).is_ok());
    assert_eq!(capture.bound.len(),2); assert!(capture.all.is_empty());
}

#[cfg(test)]
fn check_cpp_owner_include_roots() {
    use CppWordOrigin::*;
    assert!(cpp_literal_control("-fstack-protector",|origin|origin==Literal));
    assert!(cpp_literal_control("-DNAME=\"exact/path\"",|origin|origin==PreprocessorDefine));
    assert!(!cpp_literal_control("-DNAME=\"exact/path\"",|origin|origin==Unknown));
    assert!(!cpp_literal_control("-D/path=other",|origin|origin==Literal));
    assert!(!cpp_literal_control("-fprofile-use=generated/file",|origin|origin==Literal));
    assert!(!cpp_literal_control("-fstack-protector",|origin|origin==Unknown));
    assert!(cpp_literal_control("-g0",|origin|origin==UserCompileFlag));
    assert!(cpp_literal_control("-fstack-protector",|origin|origin==UserCompileFlag));
    assert!(!cpp_literal_control("-fprofile-use=generated/file",|origin|origin==UserCompileFlag));
    assert!(!cpp_literal_control("@operand",|origin|origin==UserCompileFlag));
    assert!(!cpp_literal_control("-Brelative",|origin|origin==UserCompileFlag));
    assert!(cpp_literal_control("-DLOCAL=1",|origin|origin==UserCompileFlag));
    assert!(!cpp_literal_control("-DLOCAL=generated/path",|origin|origin==UserCompileFlag));
    assert!(!cpp_literal_control("-fprofile-use=relative",|origin|origin==UserCompileFlag));
    assert!(!cpp_literal_control("word",|origin|origin==UserCompileFlag));
    let chunks=slug_build_api_v2::cc_features::parse_cc_string("%{user_compile_flags}").unwrap();
    assert_eq!(CppWordOrigin::from_chunks(&chunks,true),UserCompileFlag);
    assert_eq!(CppWordOrigin::from_chunks(&chunks,false),Unknown);
    assert!(cpp_literal_control("-fnew-literal-option",|origin|origin==Literal));
    assert!(compiler_parent_word("/usr/bin/gcc","/usr/bin"));
    assert!(!compiler_parent_word("/usr/bin/gcc","/opt/bin"));
    assert!(!compiler_parent_word("/usr/../bin/gcc","/usr/../bin"));
    fn proof(root:&str, include:&str, owner:&str, typed:&str, compiler:&str, origin:CppWordOrigin, wrong_dotd:bool) -> CommandFingerprint {
        let rel="external/rules_cc+/pkg/object.o";
        let dotd_rel="external/rules_cc+/pkg/object.d";
        let object=format!("{root}/{rel}");
        let dotd=format!("{}/{dotd_rel}",if wrong_dotd {"bazel-out/foreign/bin"} else {root});
        let argv=vec![compiler.into(),"-c".into(),"external/rules_cc+/pkg/source.cc".into(),"-o".into(),object.clone(),
            "-MF".into(),dotd.clone(),"-iquote".into(),include.into(),"-O2".into(),
            "-DNAME=\"literal/value\"".into(), format!("-B{}",compiler.rsplit_once('/').unwrap().0)];
        let inputs=[FieldArtifact{path:"external/rules_cc+/pkg/source.cc",id:FieldArtifactId::Source("external/rules_cc+/pkg/source.cc"),kind:FieldArtifactKind::File}];
        let primary=FieldArtifactId::Produced{action:2,output:1};
        let outputs=[FieldArtifact{path:&dotd,id:FieldArtifactId::Produced{action:2,output:0},kind:FieldArtifactKind::File},
            FieldArtifact{path:&object,id:primary,kind:FieldArtifactKind::File}];
        let paired=[OutputPath::Bin(dotd_rel.into()),OutputPath::Bin(rel.into())];
        let origins=[Literal,Source,Literal,Object,Literal,Dotd,Literal,origin,Literal,PreprocessorDefine,Literal];
        let roots=CppRoots {owner,outputs:&paired,typed_bin:Some(typed)};
        raw_fingerprint(argv.iter()).unwrap().cpp(cpp_project(&DeclaredSpawnFields{argv:&argv,fixed:&[],inputs:&inputs,outputs:&outputs,primary},
            Some(["external/rules_cc+/pkg/source.cc",&object,&dotd]),Some(&origins),Some(roots),true))
    }
    let left=proof("bazel-out/opt/bin","bazel-out/opt/bin/external/rules_cc+","@@rules_cc+//pkg:lib","bazel-out/opt/bin","/usr/bin/gcc",QuoteInclude,false);
    let right=proof("bazel-out/slug/bin","bazel-out/slug/bin/external/rules_cc+","@@rules_cc+//pkg:lib","bazel-out/slug/bin","/usr/bin/gcc",QuoteInclude,false);
    assert!(left.normalized.is_some_and(|row|row.complete));
    assert_eq!(left.normalized,right.normalized);
    assert_eq!(left.cpp_words.as_ref().unwrap()[0].role,"compiler_path");
    assert_eq!(left.cpp_words.as_ref().unwrap()[8].role,"owner_bin_root");
    assert_eq!(left.cpp_words.as_ref().unwrap()[11].role,"compiler_directory_path");
    for bad in [
        proof("bazel-out/slug/bin","bazel-out/foreign/bin/external/rules_cc+","@@rules_cc+//pkg:lib","bazel-out/slug/bin","/usr/bin/gcc",QuoteInclude,false),
        proof("bazel-out/slug/bin","bazel-out/slug/bin/external/rules_cc+/foreign","@@rules_cc+//pkg:lib","bazel-out/slug/bin","/usr/bin/gcc",QuoteInclude,false),
        proof("bazel-out/slug/bin","bazel-out/slug/bin/external/rules_cc+","@@other//pkg:lib","bazel-out/slug/bin","/usr/bin/gcc",QuoteInclude,false),
        proof("bazel-out/slug/bin","bazel-out/slug/bin/external/rules_cc+","@@rules_cc+//pkg:lib","bazel-out/foreign/bin","/usr/bin/gcc",QuoteInclude,false),
        proof("bazel-out/slug/bin","bazel-out/slug/bin/external/rules_cc+","@@rules_cc+//pkg:lib","bazel-out/slug/bin","/usr/bin/gcc",Unknown,false),
        proof("bazel-out/slug/bin","bazel-out/slug/bin/external/rules_cc+","@@rules_cc+//pkg:lib","bazel-out/slug/bin","/usr/bin/gcc",QuoteInclude,true),
    ] { assert!(bad.normalized.is_some_and(|row|!row.complete)); }
    let foreign_tool=proof("bazel-out/slug/bin","bazel-out/slug/bin/external/rules_cc+","@@rules_cc+//pkg:lib","bazel-out/slug/bin","/opt/bin/gcc",QuoteInclude,false);
    assert_ne!(left.normalized,foreign_tool.normalized);
}
