//! The single-use Query permit is spent at dispatch. Only the reviewed
//! two-site command may carry its authenticated result to a second claim.
use slug_loading_v2::SelectedExtensionProcessInputKey;

use super::*;
use crate::runtime::dice::source_preparation::locked_query;
use crate::runtime::installed_cquery_admission::InstalledCqueryAdmission;

fn refused(reason: &'static str) -> NativeDemandSessionError {
    NativeDemandSessionError::SelectedExtensionCheckpointRefused {
        ordinal: 1,
        stage: "handoff",
        reason: reason.into(),
    }
}

impl ActiveSelectedExtension<'_> {
    pub(in crate::runtime::dice) fn execute_locked_query(
        mut self,
        permit: locked_query::LaunchPermit,
        root: CqueryCommandRoot,
        policy: &InstalledCqueryAdmission,
        inputs: [slug_workspace_v2::FileContentDigest; 3],
    ) -> Result<(), NativeDemandSessionError> {
        let handoff = permit.is_handoff();
        let result = (|| {
            permit.check(self.guard.command(), &self.view)?;
            // A capture failure can follow execution. Never retry.
            eprintln!("SLUG_LOCKED_QUERY_DISPATCH ordinal=0");
            let mut observation = self.dispatch_selected_view(None, handoff)?;
            permit.finish(self.guard.command(), &self.view, &observation)?;
            if handoff {
                self.record_selected_process(&mut observation, None)
                    .map(Some)
            } else {
                Ok(None)
            }
        })();
        let replay = match result {
            Ok(Some(replay)) => replay,
            other => {
                self.discard()?;
                return other.map(drop);
            }
        };

        let session = self.guard.command().repository_session;
        let images = self.tool_image_paths();
        let records = match self.advance_for_replay(&replay) {
            Ok(records) => records,
            Err(error) => return self.guard.abort(error),
        };
        let advanced = self.guard.command().selected_extension_process.dupe();
        let NativeCommandOutcome::Claimed(mut claim) =
            self.drive_after_replay(root, &replay, records, true)?
        else {
            return Err(refused("missing_generate"));
        };
        let query = records.result();
        let check = (|| {
            let command = claim.guard.command();
            let prefix = claim.observed.prefix();
            if command.repository_session != session
                || !Arc::ptr_eq(command.extension_discovery_scope()?, replay.command_scope())
                || !advanced.as_ref().is_some_and(|input| {
                    input.is_scratch_child_pair() && input.has_ordinary_replay()
                })
                || !SelectedExtensionProcessInputKey::equality(
                    &advanced,
                    &command.selected_extension_process,
                )
                || prefix.owner() != query.prefix().owner()
                || prefix.process_index() != 1
                || !prefix.predecessor().is_some_and(|p| p.same_instance(query))
                || !claim
                    .predecessor()?
                    .is_some_and(|p| p.records().is_ok_and(|r| r.result().same_instance(query)))
            {
                return Err(refused("foreign_generate"));
            }
            let expected = InstalledCqueryAdmission::generate_tool_policy().map_err(refused)?;
            if policy.tool_policy(&claim.observed)? != (expected, false) {
                return Err(refused("unexpected_generate_policy"));
            }
            Ok(expected)
        })();
        drop(advanced);
        let tools = match check {
            Ok(tools) => tools,
            Err(error) => return claim.guard.abort(error),
        };
        let active = claim.prepare(tools)?;
        let prefix = active
            .view
            .facts()
            .profile()
            .tool_sources()
            .prefix()
            .prefix();
        let checked = if !matches!(
            active.require_process_execution(),
            Err(NativeDemandSessionError::SelectedExtensionProcessRefused)
        ) || !prefix.predecessor().is_some_and(|p| p.same_instance(query))
        {
            Err("generate_authority")
        } else if images.iter().all(Option::is_none) || images != active.tool_image_paths() {
            Err("generate_tool_reuse")
        } else {
            locked_query::verify_prepared(&active.view).and_then(|current| {
                (current == inputs)
                    .then_some(())
                    .ok_or("changed_workspace_data")
            })
        };
        drop(replay);
        active.discard()?;
        checked.map_err(refused)
    }

    // Retain only path evidence. Preparation must independently validate
    // any previous image before reusing its private backing directory.
    fn tool_image_paths(&self) -> [Option<std::path::PathBuf>; 3] {
        self.view
            .sources()
            .tools()
            .captured_images()
            .map(|image| image.map(|i| i.test_path().to_owned()))
    }
}
