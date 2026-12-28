//! Selected word zero from the digest-bound release Rustc parameter witnesses.

use serde_json::Value;
use serde_json::json;
use sha2::Digest;
use sha2::Sha256;
use slug_analysis_v2::ConfigurationKind;
use slug_analysis_v2::ConfiguredNodeKind;
use slug_analysis_v2::ConfiguredSpawnActionView;
use slug_identity_v2::CanonicalLabel;

use super::BuildCommandEvaluation;
use super::edges::EdgeGraph;
use super::edges::InputRef;
use crate::runtime::aquery_receipt;
use crate::runtime::aquery_receipt::RustcCallRangeRequest;

pub(super) const OWNER: &str = "@@//app/slug_cli_v2:slug";

const SOURCE: &str = "app/slug_cli_v2/bootstrap_main.rs";
const PARAM_LIMIT: usize = 4 << 20;
const WORD_LIMIT: usize = 4096;
const ACTION_LIMIT: usize = 8192;

/// Find the sole selected dirname call without rendering or walking the
/// CrateInfo members. The fixture only attests the range of this callback.
pub(super) fn pinned_dirname_request(
    evaluation: &BuildCommandEvaluation,
) -> Result<RustcCallRangeRequest<'_>, &'static str> {
    pinned_rustc_dirname_request(evaluation, false, CacheMapper::Dirname)
}

pub(super) fn pinned_cache_dirname_request(
    evaluation: &BuildCommandEvaluation,
) -> Result<RustcCallRangeRequest<'_>, &'static str> {
    pinned_rustc_dirname_request(evaluation, true, CacheMapper::Dirname)
}

pub(super) fn pinned_cache_extern_request(
    evaluation: &BuildCommandEvaluation,
) -> Result<RustcCallRangeRequest<'_>, &'static str> {
    pinned_rustc_dirname_request(evaluation, true, CacheMapper::Extern)
}

pub(super) fn pinned_cache_mapper_pair_request(
    evaluation: &BuildCommandEvaluation,
) -> Result<RustcCallRangeRequest<'_>, &'static str> {
    pinned_rustc_dirname_request(evaluation, true, CacheMapper::Pair)
}

enum CacheMapper {
    Dirname,
    Extern,
    Pair,
}

fn pinned_rustc_dirname_request(
    evaluation: &BuildCommandEvaluation,
    cache: bool,
    mapper: CacheMapper,
) -> Result<RustcCallRangeRequest<'_>, &'static str> {
    let (ordinal, _, action, node) = pinned_rustc_owner_scope(evaluation, cache)?;
    let spawn = ConfiguredSpawnActionView::from_configured_action(action)?;
    let mut work = if cache { 65_536 } else { usize::MAX };
    let binding = aquery_receipt::bind_crate_dirname(spawn.spec(), node.providers(), &mut work)
        .map_err(|_| "rustc_dirname_call")?;
    if cache {
        match mapper {
            CacheMapper::Dirname => RustcCallRangeRequest::cache_mapper(action, ordinal, &binding, None),
            CacheMapper::Extern => RustcCallRangeRequest::cache_mapper(action, ordinal, &binding, Some(node.providers())),
            CacheMapper::Pair => RustcCallRangeRequest::cache_pair(action, ordinal, &binding, node.providers()),
        }
    } else {
        Ok(RustcCallRangeRequest::bootstrap(action, ordinal, binding.call))
    }
}

pub(super) fn pinned_cache_owner_scope(
    evaluation: &BuildCommandEvaluation,
) -> Result<(usize, usize, &slug_analysis_v2::ConfiguredNodeResult), &'static str> {
    pinned_rustc_owner_scope(evaluation, true).map(|(rustc, first, _, owner)| (first, rustc, owner))
}

pub(super) fn pinned_cache_wrapper_request(
    evaluation: &BuildCommandEvaluation,
    path_roles: bool,
) -> Result<aquery_receipt::rustc_wrapper::Request<'_>, &'static str> {
    let (ordinal, _, action, node) = pinned_rustc_owner_scope(evaluation, true)?;
    aquery_receipt::rustc_wrapper::Request::new(action, ordinal, path_roles.then(|| node.providers()))
}

fn pinned_rustc_owner_scope(
    evaluation: &BuildCommandEvaluation,
    cache: bool,
) -> Result<(usize, usize, &slug_analysis_v2::ConfiguredAction, &slug_analysis_v2::ConfiguredNodeResult), &'static str> {
    let requested = evaluation.sole_requested_analysis()?;
    let requested_key = requested
        .configured_target_key()
        .ok_or("rustc_requested_owner")?;
    let bootstrap = CanonicalLabel::parse(OWNER).expect("fixed Bootstrap Rustc label");
    let label = if cache {
        CanonicalLabel::parse(aquery_receipt::CACHE_RUSTC_OWNER).expect("fixed cache Rustc label")
    } else {
        bootstrap.clone()
    };
    if requested_key.label() != &bootstrap {
        return Err("rustc_requested_owner");
    }
    let mut selected = None;
    let mut ordinal = 0;
    for (owner, node) in evaluation.analyses().enumerate() {
        if owner == ACTION_LIMIT {
            return Err("rustc_owner_bound");
        }
        let first = ordinal;
        for action in node.actions() {
            if ordinal == ACTION_LIMIT {
                return Err("rustc_action_bound");
            }
            let index = ordinal;
            ordinal += 1;
            let key = action.context().owner();
            if key.label() != &label
                || key.configuration().kind() != ConfigurationKind::Target
                || !action
                    .spawn_spec()
                    .is_some_and(|spawn| spawn.mnemonic() == "Rustc")
            {
                continue;
            }
            if node.kind() != &ConfiguredNodeKind::Rule
                || node.configured_target_key() != Some(key)
                || node.actual_configured_target() != Some(key)
                || selected.replace((index, first, action, node)).is_some()
            {
                return Err("rustc_selected_declaration");
            }
        }
    }
    let (ordinal, first, action, node) = selected.ok_or("rustc_selected_declaration")?;
    let spawn = ConfiguredSpawnActionView::from_configured_action(action)?;
    let output_bound = if cache {
        cache_primary(node.providers(), spawn.owner(), spawn.spec())
    } else {
        spawn.owner() == requested_key
            && aquery_receipt::selected_bootstrap_rustc(spawn.owner(), spawn.spec())
    };
    if !output_bound {
        return Err("rustc_selected_declaration");
    }

    Ok((ordinal, first, action, node))
}

fn cache_primary(
    providers: &slug_build_api_v2::ProviderCollection,
    owner: &slug_analysis_v2::ConfiguredTargetKey,
    spawn: &slug_build_api_v2::SpawnSpec,
) -> bool {
    use slug_build_api_v2::ActionOutputKind;
    use slug_build_api_v2::AnalysisArtifact;
    use slug_build_api_v2::AnalysisValueKind;
    use slug_build_api_v2::ProviderId;

    let id = ProviderId::new("@@rules_rust+//rust/private:providers.bzl", "CrateInfo")
        .expect("fixed rules_rust CrateInfo identity");
    let Some(provider) = providers.user(&id) else { return false; };
    let Some(primary) = spawn.outputs().first() else { return false; };
    let artifact_owner = owner.artifact_owner();
    // A pinned release library can keep the compiler output behind its public
    // output's alias. Either admitted field must name the actual output object.
    ["rustc_output", "output"].into_iter().any(|field| {
        matches!(provider.field(field).map(|value| value.kind()),
            Some(AnalysisValueKind::Artifact(AnalysisArtifact::Derived { owner, output }))
                if owner == &artifact_owner && output == primary && output.kind() == ActionOutputKind::File)
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Coordinates {
    pub(super) action: usize,
    pub(super) producer: usize,
    pub(super) output: usize,
}

struct Blob {
    sha256: [u8; 32],
    bytes: usize,
}

impl Blob {
    fn read(value: &Value, maximum: usize) -> Result<Self, &'static str> {
        let (hash, size) = value
            .as_str()
            .and_then(|value| value.split_once('/'))
            .ok_or("invalid Rustc witness digest")?;
        if size.len() > 19
            || size.starts_with('0')
            || !size.bytes().all(|byte| byte.is_ascii_digit())
        {
            return Err("invalid Rustc witness byte count");
        }
        let bytes = size
            .parse::<usize>()
            .ok()
            .filter(|&value| value > 0 && value <= maximum)
            .ok_or("Rustc witness byte count exceeds its bound")?;
        Ok(Self {
            sha256: hash_digest(hash)?,
            bytes,
        })
    }

    fn matches(&self, string: &str) -> bool {
        string.len() == self.bytes && <[u8; 32]>::from(Sha256::digest(string)) == self.sha256
    }
}

fn hash_digest(value: &str) -> Result<[u8; 32], &'static str> {
    let mut digest = [0; 32];
    if value.bytes().any(|byte| byte.is_ascii_uppercase()) {
        return Err("invalid Rustc witness SHA-256");
    }
    hex::decode_to_slice(value, &mut digest).map_err(|_| "invalid Rustc witness SHA-256")?;
    Ok(digest)
}

fn number(value: &Value, limit: usize) -> Result<usize, &'static str> {
    value
        .as_u64()
        .and_then(|value| usize::try_from(value).ok())
        .filter(|&value| value <= limit)
        .ok_or("invalid Rustc witness count")
}

fn primary_path(raw: &Value) -> Result<&str, &'static str> {
    let path = raw.as_str().ok_or("missing Rustc primary path")?;
    let mut parts = path.split('/');
    if parts.next() != Some("bazel-out")
        || !parts.next().is_some_and(|config| {
            !config.is_empty()
                && !matches!(config, "." | "..")
                && config
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_-.".contains(&byte))
        })
        || !parts.eq(["bin", "app", "slug_cli_v2", "slug"])
        || path.len() > 1024
    {
        return Err("invalid selected Rustc primary path");
    }
    Ok(path)
}

fn require_fields(value: &Value, names: &[&str]) -> Result<(), &'static str> {
    if !value.as_object().is_some_and(|row| {
        row.len() == names.len() && names.iter().all(|name| row.contains_key(*name))
    }) {
        return Err("malformed Rustc crate-root fixture shape");
    }
    Ok(())
}

fn check_parameter(
    primary: &str,
    path: &Value,
    ordinal: &Value,
    digest: &Value,
    lines: &Value,
    word: &Blob,
) -> Result<(), &'static str> {
    let bytes = Blob::read(digest, PARAM_LIMIT)?.bytes;
    let lines = number(lines, 65_536)?;
    if path.as_str() != Some(format!("{primary}-0.params").as_str())
        || number(ordinal, 65_535)? == 0
        || lines == 0
        || word.bytes + lines > bytes
    {
        return Err("invalid selected Rustc parameter binding");
    }
    Ok(())
}

pub(super) struct BazelWitness<'a> {
    pub(super) primary: &'a str,
    word: Blob,
}

impl<'a> BazelWitness<'a> {
    pub(super) fn read(row: &'a Value) -> Result<Self, &'static str> {
        require_fields(
            row,
            &[
                "target",
                "runner",
                "spawn_rows",
                "primary",
                "output_digest",
                "param_path",
                "param_argv_index",
                "param_digest",
                "param_lines",
                "param_first_word_digest",
            ],
        )?;
        Blob::read(&row["output_digest"], 512 << 20)?;
        let primary = primary_path(&row["primary"])?;
        let word = Blob::read(&row["param_first_word_digest"], WORD_LIMIT)?;
        if row["target"].as_str() != Some("//app/slug_cli_v2:slug")
            || row["runner"].as_str() != Some("local")
            || row["spawn_rows"].as_u64() != Some(1)
        {
            return Err("Bazel crate-root witness lacks its selected local Rustc");
        }
        check_parameter(
            primary,
            &row["param_path"],
            &row["param_argv_index"],
            &row["param_digest"],
            &row["param_lines"],
            &word,
        )?;
        Ok(Self { primary, word })
    }

    pub(super) fn matches_word(&self, candidate: &str) -> bool {
        self.word.matches(candidate)
    }
}

pub(super) struct BazelCapture<'a> {
    pub(super) witness: &'a BazelWitness<'a>,
    pub(super) coordinates: Option<Coordinates>,
}

pub(super) struct Fixture<'a> {
    pub(super) bazel: BazelWitness<'a>,
    supplied: Option<SlugWitness>,
}

struct SlugWitness {
    primary: String,
    coordinates: Coordinates,
    word: Blob,
    declarations_sha256: [u8; 32],
    action_count: usize,
}

impl<'a> Fixture<'a> {
    pub(super) fn read(value: &'a Value) -> Result<Self, &'static str> {
        let supplied = if value.as_object().is_some_and(|row| row.len() == 1) {
            require_fields(value, &["bazel"])?;
            None
        } else {
            require_fields(value, &["bazel", "slug_crate_root", "slug_parameter"])?;
            Some(SlugWitness::read(
                &value["slug_crate_root"],
                &value["slug_parameter"],
            )?)
        };
        Ok(Self {
            bazel: BazelWitness::read(&value["bazel"])?,
            supplied,
        })
    }
}

/// Consume the first shared terminal, including any refusal. A second render
/// for a different observer cannot repair a failed or incomplete observation.
pub(super) struct Terminal {
    requested: bool,
    result: Option<Result<SlugWitness, &'static str>>,
}

impl Terminal {
    pub(super) fn new(fixture: Option<&Fixture<'_>>) -> Self {
        Self {
            requested: fixture.is_some_and(|fixture| fixture.supplied.is_none()),
            result: None,
        }
    }

    pub(super) fn pending(&self) -> bool {
        self.requested && self.result.is_none()
    }

    pub(super) fn observe<E>(
        &mut self,
        rendered: Result<(String, String), E>,
    ) -> Result<(String, String), E> {
        if self.pending() {
            self.result = Some(match &rendered {
                Ok((_, stderr)) => SlugWitness::from_terminal(stderr),
                Err(_) => Err("Rustc crate-root render unavailable"),
            });
        }
        rendered
    }
}

impl SlugWitness {
    fn from_terminal(stderr: &str) -> Result<Self, &'static str> {
        const INVALID: &str = "invalid Rustc crate-root terminal";
        const DECLARATION: &str = "slug_graph_receipt";
        const PARAMETER: &str = "slug_rustc_parameter_projection";
        const ROOT: &str = "slug_rustc_crate_root_projection";
        let mut declaration = None;
        let mut parameter = None;
        let mut root = None;
        let mut graph_bytes = 4096usize;
        let mut sections = 8usize;
        for line in stderr.lines() {
            let (name, bound) = if line.starts_with(r#"{"slug_graph_receipt":"#) {
                graph_bytes = graph_bytes.checked_sub(line.len() + 1).ok_or(INVALID)?;
                sections = sections.checked_sub(1).ok_or(INVALID)?;
                (DECLARATION, 512)
            } else if line.starts_with(r#"{"slug_rustc_parameter_projection":"#) {
                (PARAMETER, 4096)
            } else if line.starts_with(r#"{"slug_rustc_crate_root_projection":"#) {
                (ROOT, 1024)
            } else if line.starts_with(r#"{"slug_rustc_parameter_coverage":"#)
                || line.starts_with(r#"{"slug_graph_receipt_refusal":"#)
            {
                return Err("Rustc crate-root terminal refused");
            } else {
                continue;
            };
            if line.len() >= bound {
                return Err(INVALID);
            }
            let mut envelope: Value = serde_json::from_str(line).map_err(|_| INVALID)?;
            require_fields(&envelope, &[name])?;
            let row = envelope[name].take();
            // These flat records contain no colons in keys or scalar values.
            // Reject repeated keys which JSON object decoding would collapse.
            if line.matches(':').count() != 1 + row.as_object().ok_or(INVALID)?.len() {
                return Err(INVALID);
            }
            let slot = match name {
                DECLARATION if row["section"] != "aquery_declarations" => continue,
                DECLARATION => &mut declaration,
                PARAMETER => &mut parameter,
                _ => &mut root,
            };
            if slot.replace(row).is_some() {
                return Err("duplicate Rustc crate-root terminal record");
            }
        }
        let declaration = declaration.ok_or("missing Rustc declaration receipt")?;
        require_fields(
            &declaration,
            &[
                "version",
                "verb",
                "section",
                "rows",
                "visits",
                "encoded_bytes",
                "sha256",
            ],
        )?;
        let witness = Self::read(
            &root.ok_or("missing Rustc crate-root projection")?,
            &parameter.ok_or("missing Rustc parameter projection")?,
        )?;
        // A declaration writes two rows per action plus any Runfiles DAG rows.
        if declaration["version"].as_u64() != Some(1)
            || declaration["verb"] != "aquery"
            || number(&declaration["rows"], 2_000_000)? < 2 * witness.action_count
            || number(&declaration["encoded_bytes"], 64 << 20)? == 0
            || hash_digest(declaration["sha256"].as_str().ok_or(INVALID)?)?
                != witness.declarations_sha256
        {
            return Err("Rustc crate-root terminal declaration differs");
        }
        number(&declaration["visits"], 2_000_000)?;
        Ok(witness)
    }

    fn read(root: &Value, parameter: &Value) -> Result<Self, &'static str> {
        require_fields(
            root,
            &[
                "version",
                "action_count",
                "action",
                "producer",
                "output",
                "argument",
                "param_digest",
                "first_word_digest",
                "declarations_sha256",
            ],
        )?;
        require_fields(
            parameter,
            &[
                "version",
                "primary",
                "path",
                "argument",
                "digest",
                "lines",
                "argv_sha256",
            ],
        )?;
        let slug_primary = primary_path(&parameter["primary"])?;
        let slug_word = Blob::read(&root["first_word_digest"], WORD_LIMIT)?;
        let action_count = number(&root["action_count"], ACTION_LIMIT)?;
        let limit = action_count
            .checked_sub(1)
            .ok_or("empty Slug crate-root action table")?;
        let slug_root = Coordinates {
            action: number(&root["action"], limit)?,
            producer: number(&root["producer"], limit)?,
            output: number(&root["output"], 0)?,
        };
        let declarations_sha256 = hash_digest(root["declarations_sha256"].as_str().unwrap_or(""))?;
        hash_digest(parameter["argv_sha256"].as_str().unwrap_or(""))?;
        check_parameter(
            slug_primary,
            &parameter["path"],
            &parameter["argument"],
            &parameter["digest"],
            &parameter["lines"],
            &slug_word,
        )?;
        if root["version"].as_u64() != Some(1)
            || parameter["version"].as_u64() != Some(1)
            || slug_root.action == slug_root.producer
            || root["argument"] != parameter["argument"]
            || root["param_digest"] != parameter["digest"]
        {
            return Err("Slug crate-root projection differs from its typed parameter");
        }
        Ok(Self {
            primary: slug_primary.to_owned(),
            coordinates: slug_root,
            word: slug_word,
            declarations_sha256,
            action_count,
        })
    }
}

impl Fixture<'_> {
    pub(super) fn compare(
        &self,
        terminal: Terminal,
        evaluation: &BuildCommandEvaluation,
        bazel_graph: &EdgeGraph,
        slug_graph: &EdgeGraph,
        counterparts: &[usize],
        bazel: Option<Coordinates>,
    ) -> Result<Value, String> {
        let bazel = bazel.ok_or("Bazel lacks a selected crate-root producer")?;
        let slug = match &self.supplied {
            Some(slug) => slug,
            None => terminal
                .result
                .as_ref()
                .ok_or("Rustc crate-root was not rendered")?
                .as_ref()
                .map_err(|reason| *reason)?,
        };
        let declarations =
            aquery_receipt::declarations(evaluation).map_err(|error| error.to_string())?;
        let (digest, count) = declarations.identity();
        if *digest != slug.declarations_sha256
            || count != slug.action_count
            || count != slug_graph.actions.len()
        {
            return Err("Slug crate-root declaration identity differs".into());
        }
        let paired = Coordinates {
            action: *counterparts
                .get(bazel.action)
                .ok_or("unpaired Bazel Rustc")?,
            producer: *counterparts
                .get(bazel.producer)
                .ok_or("unpaired Bazel crate-root producer")?,
            output: bazel.output,
        };
        if paired != slug.coordinates
            || !has_crate_root_edges(bazel_graph, bazel)
            || !has_crate_root_edges(slug_graph, paired)
        {
            return Err("paired Rustc crate-root artifact or source edge differs".into());
        }
        let actions = || evaluation.analyses().flat_map(|node| node.actions());
        let rustc = actions()
            .nth(paired.action)
            .ok_or("Slug Rustc declaration is absent")?;
        let producer = actions()
            .nth(paired.producer)
            .ok_or("Slug crate-root producer is absent")?;
        if rustc.outputs().first().map(|output| output.path()) != Some(slug.primary.as_str())
            || !producer
                .outputs()
                .get(paired.output)
                .is_some_and(|output| slug.word.matches(output.path()))
        {
            return Err("Slug crate-root witness paths differ from exact action outputs".into());
        }
        Ok(json!({
            "matched": true,
            "scope": "selected Rustc forced parameter word zero",
            "bazel": {"action": bazel.action, "producer": bazel.producer, "output": bazel.output},
            "slug": {"action": paired.action, "producer": paired.producer, "output": paired.output},
        }))
    }
}

pub(super) fn has_crate_root_edges(graph: &EdgeGraph, coords: Coordinates) -> bool {
    let (Some(rustc), Some(symlink)) = (
        graph.actions.get(coords.action),
        graph.actions.get(coords.producer),
    ) else {
        return false;
    };
    let input = InputRef::Produced {
        action: coords.producer,
        output: coords.output,
    };
    let [source] = symlink.source_inputs.as_ref() else {
        return false;
    };
    coords.output == 0
        && rustc.owner == OWNER
        && rustc.family == "Rustc"
        && symlink.family == "Symlink"
        && symlink.owner_id == rustc.owner_id
        && symlink.outputs.len() == 1
        && symlink.inputs.as_ref().is_some_and(|inputs| inputs.is_empty())
        && graph
            .source_paths
            .get(*source as usize)
            .is_some_and(|source| source == SOURCE)
        && rustc.inputs.as_ref().is_some_and(|inputs| {
            input
                .pack()
                .is_ok_and(|input| inputs.binary_search(&input).is_ok())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows() -> [Value; 3] {
        let digest = format!("{}/128", "a".repeat(64));
        let declarations = "c".repeat(64);
        [
            json!({"slug_graph_receipt": {
                "version": 1, "verb": "aquery", "section": "aquery_declarations",
                "rows": 5, "visits": 80, "encoded_bytes": 128, "sha256": declarations,
            }}),
            json!({"slug_rustc_parameter_projection": {
                "version": 1, "primary": "bazel-out/slug/bin/app/slug_cli_v2/slug",
                "path": "bazel-out/slug/bin/app/slug_cli_v2/slug-0.params", "argument": 2,
                "digest": digest, "lines": 3, "argv_sha256": "b".repeat(64),
            }}),
            json!({"slug_rustc_crate_root_projection": {
                "version": 1, "action_count": 2, "action": 1, "producer": 0, "output": 0,
                "argument": 2, "param_digest": digest, "first_word_digest": format!("{}/51", "d".repeat(64)),
                "declarations_sha256": declarations,
            }}),
        ]
    }

    fn bazel_only() -> Value {
        json!({"bazel": {
            "target": "//app/slug_cli_v2:slug", "runner": "local", "spawn_rows": 1,
            "primary": "bazel-out/opt/bin/app/slug_cli_v2/slug",
            "output_digest": format!("{}/512", "1".repeat(64)),
            "param_path": "bazel-out/opt/bin/app/slug_cli_v2/slug-0.params",
            "param_argv_index": 1, "param_digest": format!("{}/140", "2".repeat(64)),
            "param_lines": 3, "param_first_word_digest": format!("{}/50", "3".repeat(64)),
        }})
    }

    fn render(rows: &[Value; 3]) -> String {
        format!("{}\n{}\n{}\n", rows[0], rows[1], rows[2])
    }

    #[test]
    fn crate_root_uses_exact_terminal_or_complete_supplied_fixture() {
        let mut input = bazel_only();
        let fixture = Fixture::read(&input).unwrap();
        let mut terminal = Terminal::new(Some(&fixture));
        assert!(terminal.pending());
        let rows = rows();
        let other = r#"{"slug_cache_rustc_parameter_projection":{}}"#;
        let stderr = format!("{other}\n{}", render(&rows));
        let rendered = terminal.observe(Ok::<_, ()>(("stdout".to_owned(), stderr.clone())));
        assert_eq!(rendered.unwrap(), ("stdout".to_owned(), stderr));
        assert!(!terminal.pending());
        let witness = terminal.result.unwrap().unwrap();
        assert_eq!(
            witness.coordinates,
            Coordinates {
                action: 1,
                producer: 0,
                output: 0
            }
        );
        input["slug_parameter"] = rows[1]["slug_rustc_parameter_projection"].clone();
        assert!(Fixture::read(&input).is_err());
        input["slug_crate_root"] = rows[2]["slug_rustc_crate_root_projection"].clone();
        let supplied = Fixture::read(&input).unwrap();
        assert!(!Terminal::new(Some(&supplied)).pending());
        assert_eq!(supplied.supplied.unwrap().coordinates, witness.coordinates);
        input["slug_crate_root"]["argument"] = json!(3);
        assert!(Fixture::read(&input).is_err());
        let mut unknown = bazel_only();
        unknown["optional"] = json!(false);
        assert!(Fixture::read(&unknown).is_err());
    }

    #[test]
    fn crate_root_rejects_ambiguous_missing_refused_or_mismatched_records() {
        let rows = rows();
        let valid = render(&rows);
        for row in &rows {
            let line = format!("{row}\n");
            assert!(SlugWitness::from_terminal(&valid.replace(&line, "")).is_err());
            assert!(SlugWitness::from_terminal(&format!("{valid}{line}")).is_err());
        }
        for refusal in [
            "slug_rustc_parameter_coverage",
            "slug_graph_receipt_refusal",
        ] {
            assert!(
                SlugWitness::from_terminal(&format!("{valid}{{\"{refusal}\":{{}}}}\n")).is_err()
            );
        }
        let repeated_key = valid.replace("\"action\":1", "\"action\":0,\"action\":1");
        assert!(SlugWitness::from_terminal(&repeated_key).is_err());
        for (i, key, value) in [
            (0, "sha256", json!("e".repeat(64))),
            (0, "rows", json!(3)),
            (0, "verb", json!("cquery")),
            (1, "argument", json!(3)),
            (1, "digest", json!(format!("{}/128", "f".repeat(64)))),
            (2, "producer", json!(1)),
            (2, "output", json!(1)),
            (2, "action_count", json!(8193)),
        ] {
            let mut changed = rows.clone();
            let record = changed[i]
                .as_object_mut()
                .unwrap()
                .values_mut()
                .next()
                .unwrap();
            record[key] = value;
            assert!(
                SlugWitness::from_terminal(&render(&changed)).is_err(),
                "{key}"
            );
        }
        let extra = r#"{"slug_graph_receipt":{"section":"configurations"}}"#;
        let sections = format!("{extra}\n").repeat(8);
        assert!(SlugWitness::from_terminal(&format!("{sections}{valid}")).is_err());
        assert!(
            SlugWitness::from_terminal(&valid.replacen('\n', &format!("{}\n", " ".repeat(512)), 1))
                .is_err()
        );
    }

    #[test]
    fn crate_root_never_retries_or_combines_failed_terminals() {
        let input = bazel_only();
        let fixture = Fixture::read(&input).unwrap();
        let rows = rows();
        for first in [Err(()), Ok((String::new(), rows[0].to_string()))] {
            let mut terminal = Terminal::new(Some(&fixture));
            let _ = terminal.observe(first);
            assert!(!terminal.pending());
            terminal
                .observe(Ok::<_, ()>((String::new(), render(&rows))))
                .unwrap();
            assert!(terminal.result.unwrap().is_err());
        }
    }
}
