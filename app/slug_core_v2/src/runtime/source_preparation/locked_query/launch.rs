//! One Query per fresh command. Only an explicit pair admission can carry
//! its result into the same owner's Generate preparation.
use dupe::Dupe;
use slug_bzlmod_v2::SelectedScratchPrefix;
use slug_identity_v2::CanonicalRepoName;
use slug_loading_v2::SelectedExtensionProcessInput;
use slug_loading_v2::SelectedExtensionProcessInputKey;

use super::refused;
use crate::runtime::dice::guest_namespace::PreparedGuestNamespaceViewLease;
use crate::runtime::dice::*;
use crate::runtime::installed_cquery_admission::InstalledCqueryAdmission;
use crate::runtime::repository_io::RepositorySessionToken;
use crate::runtime::repository_physical_root::SelectedProcessObservation;

pub(super) struct Approval(Option<CanonicalRepoName>);

impl Approval {
    pub(super) fn parse(
        bytes: &'static [u8],
    ) -> Result<(InstalledCqueryAdmission, Self), NativeDemandSessionError> {
        let expected = super::super::genuine_root::inputs_tool_policy().map_err(refused)?;
        let policy = InstalledCqueryAdmission::parse_single_query_launch(bytes, expected)
            .map_err(NativeDemandSessionError::Computation)?;
        Ok((policy, Self(None)))
    }

    pub(super) fn parse_handoff(
        bytes: &'static [u8],
    ) -> Result<(InstalledCqueryAdmission, Self), NativeDemandSessionError> {
        let expected = super::super::genuine_root::inputs_tool_policy().map_err(refused)?;
        let policy = InstalledCqueryAdmission::parse_query_handoff(bytes, expected)
            .map_err(NativeDemandSessionError::Computation)?;
        Ok((
            policy,
            Self(Some(
                CanonicalRepoName::parse("@@rules_rust++crate").unwrap(),
            )),
        ))
    }

    pub(super) fn pair_owner(&self) -> Option<CanonicalRepoName> {
        self.0.clone()
    }

    pub(super) fn bind(
        self,
        command: &NativeDemandCommand<'_>,
        scope: Arc<source_service::SourceServiceScope>,
    ) -> LaunchPermit {
        LaunchPermit {
            handoff: self.0.is_some(),
            session: command.repository_session,
            scope,
            input: command.selected_extension_process.dupe(),
        }
    }
}

// No Clone. Equality of the DICE input uses the identity of this discovery,
// not the workspace or the contents of a structurally identical prefix.
pub(in crate::runtime::dice) struct LaunchPermit {
    handoff: bool,
    session: RepositorySessionToken,
    scope: Arc<source_service::SourceServiceScope>,
    input: Option<SelectedExtensionProcessInput>,
}

impl LaunchPermit {
    pub(in crate::runtime::dice) fn is_handoff(&self) -> bool {
        self.handoff
    }

    fn live_input(
        &self,
        command: &NativeDemandCommand<'_>,
    ) -> Result<&SelectedExtensionProcessInput, NativeDemandSessionError> {
        let Some(input) = self.input.as_ref() else {
            return Err(refused("missing_discovery"));
        };
        if command.repository_session != self.session
            || !command
                .runtime
                .repository_materializer
                .session_is_active(self.session)
            || !Arc::ptr_eq(&self.scope, command.extension_discovery_scope()?)
            || !(if self.handoff {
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
        runtime.validate_selected_command_scope(&self.scope)
    }

    pub(in crate::runtime::dice) fn finish(
        self,
        command: &NativeDemandCommand<'_>,
        view: &PreparedGuestNamespaceViewLease,
        observation: &SelectedProcessObservation,
    ) -> Result<(), NativeDemandSessionError> {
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
            return Err(refused("foreign_query_result"));
        }
        check_exit(result.return_code(), result.stdout(), result.stderr()).map_err(refused)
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
    let permit = Approval(None).bind(command, scope.dupe());
    let pair = Approval(Some(
        CanonicalRepoName::parse("@@rules_rust++crate").unwrap(),
    ))
    .bind(command, scope.dupe());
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
