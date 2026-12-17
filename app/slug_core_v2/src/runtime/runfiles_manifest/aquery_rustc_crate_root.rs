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
    pinned_rustc_range_request(evaluation, false, false)
}

pub(super) fn pinned_cache_extern_request(
    evaluation: &BuildCommandEvaluation,
) -> Result<RustcCallRangeRequest<'_>, &'static str> {
    pinned_rustc_range_request(evaluation, true, false)
}

pub(super) fn pinned_cache_mapper_pair_request(
    evaluation: &BuildCommandEvaluation,
) -> Result<RustcCallRangeRequest<'_>, &'static str> {
    pinned_rustc_range_request(evaluation, true, true)
}

fn pinned_rustc_range_request(
    evaluation: &BuildCommandEvaluation,
    cache_extern: bool,
    paired_dirname: bool,
) -> Result<RustcCallRangeRequest<'_>, &'static str> {
    let (ordinal, action, node) = pinned_rustc_owner_scope(evaluation, cache_extern)?;
    let spawn = ConfiguredSpawnActionView::from_configured_action(action)?;
    let mut work = if cache_extern { 65_536 } else { usize::MAX };
    let binding = aquery_receipt::bind_crate_dirname(spawn.spec(), node.providers(), &mut work)
        .map_err(|_| "rustc_dirname_call")?;
    if paired_dirname {
        RustcCallRangeRequest::cache_pair(action, ordinal, &binding, node.providers())
    } else if cache_extern {
        RustcCallRangeRequest::cache_extern(action, ordinal, &binding, node.providers())
    } else {
        Ok(RustcCallRangeRequest::bootstrap(
            action,
            ordinal,
            binding.call,
        ))
    }
}

pub(super) fn pinned_cache_wrapper_request(
    evaluation: &BuildCommandEvaluation,
    path_roles: bool,
) -> Result<aquery_receipt::rustc_wrapper::Request<'_>, &'static str> {
    let (ordinal, action, node) = pinned_rustc_owner_scope(evaluation, true)?;
    aquery_receipt::rustc_wrapper::Request::new(action, ordinal, path_roles.then(|| node.providers()))
}

fn pinned_rustc_owner_scope(
    evaluation: &BuildCommandEvaluation,
    cache_extern: bool,
) -> Result<(usize, &slug_analysis_v2::ConfiguredAction, &slug_analysis_v2::ConfiguredNodeResult), &'static str> {
    let requested = evaluation.sole_requested_analysis()?;
    let requested_key = requested
        .configured_target_key()
        .ok_or("rustc_requested_owner")?;
    let bootstrap = CanonicalLabel::parse(OWNER).expect("fixed Bootstrap Rustc label");
    if requested_key.label() != &bootstrap {
        return Err("rustc_requested_owner");
    }
    let label = if cache_extern {
        CanonicalLabel::parse(aquery_receipt::CACHE_RUSTC_OWNER).expect("fixed cache Rustc label")
    } else {
        bootstrap
    };
    let mut selected = None;
    let mut ordinal = 0;
    for (owner, node) in evaluation.analyses().enumerate() {
        if owner == ACTION_LIMIT {
            return Err("rustc_owner_bound");
        }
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
                || selected.replace((index, action, node)).is_some()
            {
                return Err("rustc_selected_declaration");
            }
        }
    }
    let (ordinal, action, node) = selected.ok_or("rustc_selected_declaration")?;
    let spawn = ConfiguredSpawnActionView::from_configured_action(action)?;
    let output_bound = if cache_extern {
        cache_primary(node.providers(), spawn.owner(), spawn.spec())
    } else {
        spawn.owner() == requested_key
            && aquery_receipt::selected_bootstrap_rustc(spawn.owner(), spawn.spec())
    };
    if !output_bound {
        return Err("rustc_selected_declaration");
    }

    Ok((ordinal, action, node))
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
    slug_primary: &'a str,
    slug_root: Coordinates,
    slug_word: Blob,
    declarations_sha256: [u8; 32],
    action_count: usize,
}

impl<'a> Fixture<'a> {
    pub(super) fn read(value: &'a Value) -> Result<Self, &'static str> {
        require_fields(value, &["bazel", "slug_crate_root", "slug_parameter"])?;
        let bazel = BazelWitness::read(&value["bazel"])?;
        let root = &value["slug_crate_root"];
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
        let parameter = &value["slug_parameter"];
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
            bazel,
            slug_primary,
            slug_root,
            slug_word,
            declarations_sha256,
            action_count,
        })
    }

    pub(super) fn compare(
        &self,
        evaluation: &BuildCommandEvaluation,
        bazel_graph: &EdgeGraph,
        slug_graph: &EdgeGraph,
        counterparts: &[usize],
        bazel: Option<Coordinates>,
    ) -> Result<Value, String> {
        let bazel = bazel.ok_or("Bazel lacks a selected crate-root producer")?;
        let declarations =
            aquery_receipt::declarations(evaluation).map_err(|error| error.to_string())?;
        let (digest, count) = declarations.identity();
        if *digest != self.declarations_sha256
            || count != self.action_count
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
        if paired != self.slug_root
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
        if rustc.outputs().first().map(|output| output.path()) != Some(self.slug_primary)
            || !producer
                .outputs()
                .get(paired.output)
                .is_some_and(|output| self.slug_word.matches(output.path()))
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

fn has_crate_root_edges(graph: &EdgeGraph, coords: Coordinates) -> bool {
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
