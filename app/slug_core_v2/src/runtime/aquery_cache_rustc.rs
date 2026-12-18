//! Same-render parameter and selected prerequisite identity for one cache Rustc.

use std::fmt::Write as _;

use slug_analysis_v2::ConfigurationKind;
use slug_analysis_v2::ConfiguredAction;
use slug_analysis_v2::ConfiguredTargetKey;
use slug_build_api_v2::ActionOutputKind;
use slug_build_api_v2::ActionOutputMetadata;
use slug_build_api_v2::SpawnSpec;
use slug_build_api_v2::actions::ForcedMultilineParamCommitment;

use super::prerequisite_membership::Commitment;

const OWNER: &str = "@@//app/slug_reapi_cache_v2:slug_reapi_cache_v2";
const MAX_OUTPUTS: usize = 64;
const MAX_PATH: usize = 1024;
const MAX_MARKER: usize = 4096;

pub(in crate::runtime) fn selected(owner: &ConfiguredTargetKey, spawn: &SpawnSpec) -> bool {
    let label = owner.label();
    spawn.mnemonic() == "Rustc"
        && owner.configuration().kind() == ConfigurationKind::Target
        && label.package().repo().is_root()
        && label.package().package().as_str() == "app/slug_reapi_cache_v2"
        && label.target().as_str() == "slug_reapi_cache_v2"
}

#[derive(Default)]
pub(super) enum Projection {
    #[default]
    Unseen,
    Refused,
    Observed(u32, ForcedMultilineParamCommitment),
}

impl Projection {
    pub(super) fn observe(
        &mut self,
        ordinal: u32,
        spawn: &SpawnSpec,
        argv: &[String],
        ends: Option<&[usize]>,
    ) {
        *self = if matches!(self, Self::Unseen) {
            ends.and_then(|ends| spawn.observe_forced_multiline_param(argv, ends))
                .map_or(Self::Refused, |parameter| {
                    Self::Observed(ordinal, parameter)
                })
        } else {
            Self::Refused
        };
    }

    pub(super) fn ordinal(&self) -> Option<u32> {
        match self {
            Self::Observed(ordinal, _) => Some(*ordinal),
            _ => None,
        }
    }
}

/// Loan the exact action from the completed prerequisite fingerprint pass.
pub(super) struct Binding<'a> {
    action: &'a ConfiguredAction,
    ordinal: usize,
    local: usize,
    producer: [u8; 32],
}

impl<'a> Binding<'a> {
    pub(super) fn new(
        action: &'a ConfiguredAction,
        owner: &ConfiguredTargetKey,
        ordinal: usize,
        local: usize,
        producer: [u8; 32],
    ) -> Option<Self> {
        let spawn = action.spawn_spec()?;
        if action.context().owner() != owner || !selected(owner, spawn) {
            return None;
        }
        Some(Self {
            action,
            ordinal,
            local,
            producer,
        })
    }

    fn append(
        &self,
        projection: &Projection,
        declarations: &[u8; 32],
        action_count: usize,
        membership: &Commitment,
        output: &mut String,
    ) {
        let Projection::Observed(ordinal, parameter) = projection else {
            return;
        };
        let outputs = self.action.outputs();
        if *ordinal as usize != self.ordinal
            || self.ordinal >= action_count
            || self.local >= action_count
            || !(1..=MAX_OUTPUTS).contains(&outputs.len())
            || outputs[0].path() != parameter.primary
        {
            return;
        }
        let Some(configuration) = self
            .action
            .context()
            .owner()
            .configuration()
            .slug_configuration()
        else {
            return;
        };
        // This fixed terminal-control allowance is separate from the settled
        // prerequisite and authored proof work, like the bootstrap Rustc
        // parameter marker. Only already completed facts reach this writer.
        let Some(quote) = 1024usize.checked_add(parameter.primary.len())
            .and_then(|quote| quote.checked_add(parameter.path.len()))
            .and_then(|quote| outputs.iter().try_fold(quote, |quote, file| {
                quote.checked_add(file.path().len())?.checked_add(3)
            }))
        else {
            return;
        };
        if quote > MAX_MARKER {
            return;
        }
        let config = configuration.projection();
        let prefix = format!("bazel-out/{}/bin/", config.path_component());
        if outputs.iter().any(|file| {
            file.kind() != ActionOutputKind::File
                || file.metadata() != ActionOutputMetadata::Ordinary
                || file.root().configuration() != configuration
                || file.path().len() > MAX_PATH
                || !file.path().starts_with(&prefix)
                || file
                    .path()
                    .split('/')
                    .any(|part| part.is_empty() || matches!(part, "." | ".."))
                || !file
                    .path()
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_./-".contains(&byte))
        }) {
            return;
        }
        let mut marker = String::with_capacity(quote);
        write!(marker, concat!(
            r#"{{"slug_cache_rustc_parameter_projection":{{"version":1,"owner":"{}","configuration":"{}","#,
            r#""action_count":{},"action":{},"local":{},"producer_sha256":"{}","declarations_sha256":"{}","#,
            r#""prerequisite_count":{},"prerequisite_sha256":"{}","primary":"{}","path":"{}","#,
            r#""argument":{},"digest":"{}","lines":{},"argv_sha256":"{}","outputs":["#,
        ), OWNER, config, action_count, self.ordinal, self.local, hex::encode(self.producer),
           hex::encode(declarations), membership.count, hex::encode(membership.digest),
           parameter.primary, parameter.path, parameter.argument, parameter.digest,
           parameter.lines, parameter.argv_sha256).unwrap();
        for (index, file) in outputs.iter().enumerate() {
            if index != 0 {
                marker.push(',');
            }
            write!(marker, r#""{}""#, file.path()).unwrap();
        }
        marker.push_str("]}}\n");
        if marker.len() <= quote {
            output.push_str(&marker);
        }
    }
}

/// A marker is reachable only from a successful prerequisite settlement with
/// the exact selected declaration binding. It has no general proof allowance.
pub(super) fn append_completed(
    projection: &Projection,
    declarations: &[u8; 32],
    action_count: usize,
    completed: Option<&(Commitment, Option<Binding<'_>>)>,
    output: &mut String,
) {
    if let Some((membership, Some(binding))) = completed {
        binding.append(projection, declarations, action_count, membership, output);
    }
}

#[test]
fn cache_rustc_terminal_marker_requires_completed_membership_at_zero_residual() {
    use std::sync::Arc;
    use slug_analysis_v2::{ConfigurationKey, ConfiguredActionOwnerContext, ConfiguredNodeResult};
    use slug_build_api_v2::{
        ActionOutput, ActionSpec, ArtifactInputs, DerivedArtifactRoot, NoopArgsDirectoryContext,
        ProviderCollection, RetainedArgCall, RetainedArgsRecipe, RetainedCommandLine,
        RetainedCommandLineSegment, RetainedParamFileFormat, RetainedScalarArg,
        RetainedScalarValue, RetainedSpawnArgsSnapshot, RetainedSpawnInvocation,
        RetainedSpawnParamFilePolicy, RunfilesPackageDepset, SpawnExecutable,
    };
    use slug_configuration_v2::{NormalizedBazelPath, SlugConfiguration};
    use slug_configuration_v2::native::host::{AutoCpuToken, HostConversionInputs, HostPathFlavor};
    use slug_identity_v2::CanonicalLabel;

    let host = HostConversionInputs::new(
        Some(AutoCpuToken::K8), Some(HostPathFlavor::Unix), None, Arc::from([]), Arc::from([]),
    ).unwrap();
    let configuration = SlugConfiguration::default_target(&host).unwrap();
    let root = DerivedArtifactRoot::bin(configuration.clone()).unwrap();
    let primary = ActionOutput::new(
        root, "app/slug_reapi_cache_v2/libslug_reapi_cache_v2.rlib", ActionOutputKind::File,
    );
    let owner = ConfiguredTargetKey::new(CanonicalLabel::parse(OWNER).unwrap(), ConfigurationKey::from_slug(configuration));
    let context = Arc::new(ConfiguredActionOwnerContext::unresolved_default(owner.clone()).unwrap());
    let recipe = RetainedArgsRecipe::new(
        vec![RetainedArgCall::Scalar(RetainedScalarArg::new(
            None::<&str>, RetainedScalarValue::String("--cfg=one".into()), None::<&str>,
        ))], RetainedParamFileFormat::Multiline,
    );
    let spawn = SpawnSpec::new(
        RetainedSpawnInvocation::Executable(SpawnExecutable::Path(
            NormalizedBazelPath::new(HostPathFlavor::Unix, "process_wrapper").unwrap(),
        )),
        RetainedCommandLine::new(vec![RetainedCommandLineSegment::ArgsSnapshot(
            RetainedSpawnArgsSnapshot::new(recipe, Some(RetainedSpawnParamFilePolicy::new("@%s", true))),
        )]),
        ArtifactInputs::new(Vec::new()), ArtifactInputs::new(Vec::new()),
        vec![primary], None, Default::default(), Default::default(), "Rustc", None::<&str>,
    );
    let node = ConfiguredNodeResult::new_rule(
        owner.clone(), ProviderCollection::from_values(Vec::new(), false).unwrap(), None, RunfilesPackageDepset::empty(),
    ).with_action_specs(vec![ActionSpec::spawn(spawn)], vec![context]).unwrap();
    let action = &node.actions()[0];
    let spawn = action.spawn_spec().unwrap();
    let observed = spawn.observe_unspilled_argv(&NoopArgsDirectoryContext, Vec::with_capacity(2)).unwrap();
    let mut projection = Projection::Unseen;
    projection.observe(0, spawn, observed.argv(), Some(observed.segment_ends()));
    assert_eq!(projection.ordinal(), Some(0));

    // The fingerprint fixture is synthetic; the commitment and its charge use
    // the same completed membership operation as the ordinary writer.
    let fingerprint = [7; 32];
    let offer = (4096, 4096);
    let mut measured = offer;
    let membership = Commitment::from_fingerprints(&mut [fingerprint], &mut measured).unwrap();
    let mut ordinary = (offer.0 - measured.0, offer.1 - measured.1);
    let exact = Commitment::from_fingerprints(&mut [fingerprint], &mut ordinary).unwrap();
    assert_eq!(exact, membership);
    assert_eq!(ordinary, (0, 0));
    let binding = Binding::new(action, &owner, 0, 0, fingerprint).unwrap();
    let completed = Some((exact, Some(binding)));
    let mut output = String::new();
    append_completed(&projection, &[1; 32], 1, completed.as_ref(), &mut output);
    assert!(!output.is_empty() && output.len() <= MAX_MARKER);
    let row: serde_json::Value = serde_json::from_str(output.trim()).unwrap();
    let row = &row["slug_cache_rustc_parameter_projection"];
    assert_eq!(row["action"], 0);
    assert_eq!(row["producer_sha256"], hex::encode(fingerprint));
    assert_eq!(row["prerequisite_sha256"], hex::encode(membership.digest));
    assert_eq!(row["primary"], action.outputs()[0].path());
    assert_eq!(ordinary, (0, 0));

    for missing in [None, Some((membership, None))] {
        let mut output = String::new();
        append_completed(&projection, &[1; 32], 1, missing.as_ref(), &mut output);
        assert!(output.is_empty());
    }
    let mut output = String::new();
    append_completed(&Projection::Refused, &[1; 32], 1, completed.as_ref(), &mut output);
    assert!(output.is_empty());
}
