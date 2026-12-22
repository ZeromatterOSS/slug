//! Mint the successor permit only for a pre-admitted pair and only after
//! checking the native Query receipt on the original command.
use dupe::Dupe;
use slug_bzlmod_v2::SelectedScratchPrefix;
use slug_bzlmod_v2::SelectedScratchProcessResult;
use slug_identity_v2::CanonicalRepoName;
use slug_loading_v2::SelectedExtensionProcessInput;
use slug_loading_v2::SelectedExtensionProcessInputKey;

use super::ConfiguredGoal;
use super::LockedQueryRequest;
use super::OwnerContinuation;
use super::refused;
use crate::runtime::dice::guest_namespace::PreparedGuestNamespaceViewLease;
use crate::runtime::dice::*;
use crate::runtime::installed_cquery_admission::InstalledCqueryAdmission;
use crate::runtime::repository_io::RepositorySessionToken;
use crate::runtime::repository_physical_root::SelectedProcessObservation;
use crate::runtime::repository_physical_root::SelectedProcessReplay;

pub(super) struct Approval(Launch);

enum Launch {
    Query,
    PrepareGenerate,
    Pair,
    Owner(OwnerContinuation),
}

impl Approval {
    pub(super) fn parse(
        request: LockedQueryRequest,
    ) -> Result<(InstalledCqueryAdmission, Option<Self>), NativeDemandSessionError> {
        let expected = || super::super::genuine_root::inputs_tool_policy().map_err(refused);
        let (policy, launch) = match request {
            LockedQueryRequest::Prepare(bytes) => (InstalledCqueryAdmission::parse(bytes), None),
            LockedQueryRequest::LaunchOnce(bytes) => (
                InstalledCqueryAdmission::parse_single_query_launch(bytes, expected()?),
                Some(Launch::Query),
            ),
            LockedQueryRequest::PrepareGenerate(bytes) => (
                InstalledCqueryAdmission::parse_query_handoff(bytes, expected()?),
                Some(Launch::PrepareGenerate),
            ),
            LockedQueryRequest::LaunchPair(bytes) => (
                InstalledCqueryAdmission::parse_locked_pair_launch(bytes, expected()?),
                Some(Launch::Pair),
            ),
            LockedQueryRequest::ValidateOwner(bytes) => (
                InstalledCqueryAdmission::parse_locked_owner(bytes, expected()?),
                Some(Launch::Owner(OwnerContinuation::Discard)),
            ),
            LockedQueryRequest::ResumeConfigured(bytes) => (
                InstalledCqueryAdmission::parse_locked_configured(bytes, expected()?),
                Some(Launch::Owner(OwnerContinuation::Configured(
                    ConfiguredGoal::ObserveReservation,
                ))),
            ),
            LockedQueryRequest::ConsumeHub(bytes) => (
                InstalledCqueryAdmission::parse_locked_hub(bytes, expected()?),
                Some(Launch::Owner(OwnerContinuation::Configured(
                    ConfiguredGoal::ConsumeHub,
                ))),
            ),
            LockedQueryRequest::ConsumeRegistry(bytes) => (
                InstalledCqueryAdmission::parse_locked_registry(bytes, expected()?),
                Some(Launch::Owner(OwnerContinuation::Configured(
                    ConfiguredGoal::ConsumeRegistry,
                ))),
            ),
            LockedQueryRequest::ConsumeHost(bytes) => (
                InstalledCqueryAdmission::parse_locked_host(bytes, expected()?),
                Some(Launch::Owner(OwnerContinuation::Configured(
                    ConfiguredGoal::ConsumeHost,
                ))),
            ),
        };
        Ok((
            policy.map_err(NativeDemandSessionError::Computation)?,
            launch.map(Self),
        ))
    }

    pub(super) fn pair_input(
        &self,
        root: &CqueryCommandRoot,
    ) -> Option<SelectedExtensionProcessInput> {
        let owner = CanonicalRepoName::parse("@@rules_rust++crate").unwrap();
        match self.0 {
            Launch::Query => None,
            Launch::PrepareGenerate | Launch::Pair => Some(
                SelectedExtensionProcessInput::scratch_child_pair(root.workspace.dupe(), owner),
            ),
            Launch::Owner(_) => Some(SelectedExtensionProcessInput::scratch_child_owner(
                root.workspace.dupe(),
                owner,
            )),
        }
    }

    pub(super) fn bind(
        self,
        command: &NativeDemandCommand<'_>,
        scope: Arc<source_service::SourceServiceScope>,
    ) -> LaunchPermit {
        LaunchPermit {
            launch: self.0,
            binding: CommandBinding {
                session: command.repository_session,
                scope,
            },
            input: command.selected_extension_process.dupe(),
        }
    }
}

// No Clone. Equality of the DICE input uses the identity of this discovery,
// not the workspace or the contents of a structurally identical prefix.
pub(in crate::runtime::dice) struct LaunchPermit {
    launch: Launch,
    binding: CommandBinding,
    input: Option<SelectedExtensionProcessInput>,
}

struct CommandBinding {
    session: RepositorySessionToken,
    scope: Arc<source_service::SourceServiceScope>,
}

impl LaunchPermit {
    pub(in crate::runtime::dice) fn is_handoff(&self) -> bool {
        !matches!(self.launch, Launch::Query)
    }

    fn live_input(
        &self,
        command: &NativeDemandCommand<'_>,
    ) -> Result<&SelectedExtensionProcessInput, NativeDemandSessionError> {
        let Some(input) = self.input.as_ref() else {
            return Err(refused("missing_discovery"));
        };
        if !self.binding.is_live(command)?
            || input.is_scratch_child_owner() != matches!(self.launch, Launch::Owner(_))
            || !(if self.is_handoff() {
                input.is_scratch_child_pair() && !input.has_ordinary_replay()
            } else {
                input.prepares_scratch_child()
            })
            || !SelectedExtensionProcessInputKey::equality(
                &self.input,
                &command.selected_extension_process,
            )
        {
            return Err(refused("foreign_query_command"));
        }
        Ok(input)
    }

    pub(in crate::runtime::dice) fn check(
        &self,
        command: &NativeDemandCommand<'_>,
        view: &PreparedGuestNamespaceViewLease,
    ) -> Result<(), NativeDemandSessionError> {
        let input = self.live_input(command)?;
        let runtime = command.runtime;
        let observed = view.facts().profile().tool_sources().prefix();
        if !matches!(
            input.ordinary_predecessor(observed, &runtime.scratch_resources),
            Ok(None)
        ) {
            return Err(refused("foreign_query_prefix"));
        }
        check_scratch_files(observed.prefix()).map_err(refused)?;
        runtime.validate_selected_command_scope(&self.binding.scope)
    }

    pub(in crate::runtime::dice) fn finish(
        self,
        command: &NativeDemandCommand<'_>,
        view: &PreparedGuestNamespaceViewLease,
        observation: &SelectedProcessObservation,
    ) -> Result<Option<GeneratePermit>, NativeDemandSessionError> {
        self.live_input(command)?;
        let result = self
            .binding
            .verify_receipt(command, view, observation, || {
                refused("foreign_query_result")
            })?;
        check_exit(result.return_code(), result.stdout(), result.stderr()).map_err(refused)?;
        let owner = match self.launch {
            Launch::Query | Launch::PrepareGenerate => return Ok(None),
            Launch::Pair => None,
            Launch::Owner(continuation) => Some(continuation),
        };
        Ok(Some(GeneratePermit {
            binding: self.binding,
            query: result.dupe(),
            owner,
        }))
    }
}

impl CommandBinding {
    fn is_live(&self, command: &NativeDemandCommand<'_>) -> Result<bool, NativeDemandSessionError> {
        Ok(command.owns_command_scope
            && command.repository_session == self.session
            && command
                .runtime
                .repository_materializer
                .session_is_active(self.session)
            && Arc::ptr_eq(&self.scope, command.extension_discovery_scope()?))
    }

    fn verify_receipt<'a>(
        &self,
        command: &NativeDemandCommand<'_>,
        view: &PreparedGuestNamespaceViewLease,
        observation: &'a SelectedProcessObservation,
        foreign: impl FnOnce() -> NativeDemandSessionError,
    ) -> Result<&'a SelectedScratchProcessResult, NativeDemandSessionError> {
        observation
            .check_scope(&self.scope, &|| {
                command
                    .runtime
                    .repository_materializer
                    .session_is_active(self.session)
            })
            .map_err(NativeDemandSessionError::RepositoryWorkspace)?;
        let result = observation.result();
        let profile = view.facts().profile();
        // The profile is a field of the shared facts block. Check the
        // instance, including the exact prefix behind the native result.
        if !std::ptr::eq(observation.facts().profile(), profile)
            || !result
                .prefix()
                .same_instance(profile.tool_sources().prefix().prefix())
        {
            return Err(foreign());
        }
        Ok(result)
    }
}

pub(in crate::runtime::dice) struct GeneratePermit {
    binding: CommandBinding,
    query: SelectedScratchProcessResult,
    owner: Option<OwnerContinuation>,
}

fn generate_refused(reason: &'static str) -> NativeDemandSessionError {
    NativeDemandSessionError::SelectedExtensionCheckpointRefused {
        ordinal: 1,
        stage: "locked_generate",
        reason: reason.into(),
    }
}

impl GeneratePermit {
    pub(in crate::runtime::dice) fn check(
        &self,
        command: &NativeDemandCommand<'_>,
        view: &PreparedGuestNamespaceViewLease,
        replay: &SelectedProcessReplay,
    ) -> Result<(), NativeDemandSessionError> {
        let observed = view.facts().profile().tool_sources().prefix();
        let prefix = observed.prefix();
        let previous = command
            .selected_extension_process
            .as_ref()
            .filter(|input| {
                input.is_scratch_child_pair()
                    && input.is_scratch_child_owner() == self.owner.is_some()
            })
            .and_then(|input| {
                input
                    .ordinary_predecessor(observed, &command.runtime.scratch_resources)
                    .ok()
                    .flatten()
            });
        if !self.binding.is_live(command)?
            || !view.is_valid()
            || !Arc::ptr_eq(replay.command_scope(), &self.binding.scope)
            || prefix.process_index() != 1
            || prefix.owner() != self.query.prefix().owner()
            || !prefix
                .predecessor()
                .is_some_and(|p| p.same_instance(&self.query))
            || !previous.is_some_and(|record| record.result().same_instance(&self.query))
            || !replay
                .records()
                .map_err(NativeDemandSessionError::RepositoryWorkspace)?
                .result()
                .same_instance(&self.query)
        {
            return Err(generate_refused("foreign_generate_command"));
        }
        Ok(())
    }

    pub(in crate::runtime::dice) fn finish(
        self,
        command: &NativeDemandCommand<'_>,
        view: &PreparedGuestNamespaceViewLease,
        observation: &SelectedProcessObservation,
    ) -> Result<(usize, Option<OwnerContinuation>), NativeDemandSessionError> {
        if !self.binding.is_live(command)? {
            return Err(generate_refused("retired_generate_command"));
        }
        let result = self
            .binding
            .verify_receipt(command, view, observation, || {
                generate_refused("foreign_generate_result")
            })?;
        if result.return_code() != 0 || !result.stdout().is_empty() || !result.stderr().is_empty() {
            return Err(generate_refused("expected_silent_generate_success"));
        }
        let entries = super::super::outputs::verify_outputs(result).map_err(generate_refused)?;
        command
            .runtime
            .validate_selected_command_scope(&self.binding.scope)?;
        Ok((entries, self.owner))
    }
}

fn check_scratch_files(prefix: &SelectedScratchPrefix) -> Result<(), &'static str> {
    for (index, expected) in [
        (5, "slug_crates/config.json"),
        (7, "slug_crates/splicing_manifest.json"),
    ] {
        let Some(path) = prefix
            .process()
            .arguments()
            .get(index)
            .and_then(|arg| arg.scratch_path())
        else {
            return Err("query_scratch_operand");
        };
        if path.relative() != expected
            || !prefix.entries().iter().any(|entry| {
                entry.path() == path
                    && entry.mode() & 0o111 == 0
                    && entry
                        .blob()
                        .is_some_and(|blob| blob.download().is_none() && !blob.bytes().is_empty())
            })
        {
            return Err("query_scratch_file");
        }
    }
    Ok(())
}

fn check_exit(code: i32, stdout: &[u8], stderr: &[u8]) -> Result<(), &'static str> {
    match (code, stdout, stderr) {
        (0, [], []) => Ok(()),
        (0, _, _) => Err("unexpected_query_output"),
        _ => Err("locked_query_failed"),
    }
}

#[test]
fn locked_query_requires_silent_success() {
    assert_eq!(check_exit(0, b"", b""), Ok(()));
    assert_eq!(check_exit(1, b"", b""), Err("locked_query_failed"));
    for streams in [(b"x".as_slice(), b"".as_slice()), (b"", b"x")] {
        assert_eq!(
            check_exit(0, streams.0, streams.1),
            Err("unexpected_query_output")
        );
    }
}

#[test]
fn locked_query_permit_rejects_replaced_input_and_fresh_session() {
    use selected_tool_source::tests::Fixture;
    use selected_tool_source::tests::scratch_program;

    use crate::runtime::repository_physical_root::RepositoryRootResourceLimits;
    use crate::runtime::repository_physical_root::RepositoryRootResources;

    let mut fixture = Fixture::new(&scratch_program(1));
    let runtime = &mut fixture.runtime;
    runtime
        .enable_general_repository_workspaces_for_test(
            RepositoryRootResources::new(
                RepositoryRootResourceLimits::new(512 << 20, 512, 8 << 30).unwrap(),
            )
            .unwrap(),
            repository_workspace_retention_limits().unwrap(),
        )
        .unwrap();
    let start = || {
        runtime
            .start_child_preparation(NativeDemandRequestInputBundle {
                lockfile_mode: LockfileMode::Off,
                ..NativeDemandRequestInputBundle::normalized_initial()
            })
            .unwrap()
    };
    let mut first = start();
    let command = first.command();
    let scope = command.extension_discovery_scope().unwrap();
    let permit = Approval(Launch::Query).bind(command, scope.dupe());
    let pair = Approval(Launch::Pair).bind(command, scope.dupe());
    assert!(pair.live_input(command).is_err());
    assert!(permit.live_input(command).is_ok());
    let workspace = runtime.repository_materializer.workspace();
    for replacement in [
        SelectedExtensionProcessInput::prepare_scratch_child(workspace.dupe()),
        SelectedExtensionProcessInput::probe_scratch_child(workspace.dupe()),
    ] {
        first.command.as_mut().unwrap().selected_extension_process = Some(replacement);
        assert!(permit.live_input(first.command()).is_err());
    }
    first.discard().unwrap();
    drop(first);
    let mut second = start();
    assert!(permit.live_input(second.command()).is_err());
    second.discard().unwrap();
    drop(second);
    fixture.restored();
}
