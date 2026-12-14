//! Fixed native factory for a reserved, claimed general root. Registry callers
//! receive only the consuming command, never a root File or mount seed.
use super::mount_lease::launch::BootstrapLaunch;
use super::process_owner::ProcessPlatform;
use super::process_owner::{self};
use super::progress::command::RepositoryWorkspaceCommand;
use super::*;
impl RepositoryWorkspaceLauncher {
    pub(super) fn platform(&self) -> io::Result<ProcessPlatform> {
        match self {
            Self::Installed(installed) => Ok(installed.platform()),
            #[cfg(any(test, feature = "repository-workspace-test-support"))]
            Self::TestFixture => platform(),
        }
    }
}

#[cfg(any(test, feature = "repository-workspace-test-support"))]
pub(super) fn platform() -> io::Result<ProcessPlatform> {
    let image = std::env::var_os("SLUG_V2_BIN").ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "actual compiled CLI required for native workspace initialization",
        )
    })?;
    Ok(ProcessPlatform::compiled_cli(image.into()))
}
impl RepositoryWorkspaceCommand {
    #[cfg(test)]
    pub(in crate::runtime) async fn initialize_claimed_root(
        self,
        reservation: Arc<RepositoryWorkspaceReservation>,
        claim: Arc<crate::runtime::repository_io::reservations::SourceRootClaim>,
        resources: Arc<RepositoryRootResources>,
        scope: Arc<SourceServiceScope>,
        active: &(dyn Fn() -> bool + Sync),
    ) -> Result<Self, PhysicalRootError> {
        self.reserve_claimed_root(reservation.clone(), claim, &scope, active)?
            .bind_claimed_root(&reservation, &resources, &scope, active)
            .await
    }

    pub(in crate::runtime) async fn bind_claimed_root(
        mut self,
        reservation: &Arc<RepositoryWorkspaceReservation>,
        resources: &Arc<RepositoryRootResources>,
        scope: &Arc<SourceServiceScope>,
        active: &(dyn Fn() -> bool + Sync),
    ) -> Result<Self, PhysicalRootError> {
        let Some(claim) = self.pending_claim(reservation, scope, active)?.cloned() else {
            return Ok(self);
        };
        if !claim.belongs_to(resources) {
            return Err(PhysicalRootError::Reservation);
        }
        #[cfg(all(test, feature = "native-probe-observer"))]
        let probe = crate::runtime::probe_observer::capture();
        #[cfg(all(test, feature = "native-probe-observer"))]
        let bootstrap = probe.as_ref().and_then(|observer| {
            use crate::runtime::probe_observer::workspace_progress::Stage;
            let stage = if self.mount_domain().is_some() {
                Stage::JoinedWriterBootstrap
            } else {
                Stage::FreshWriterBootstrap
            };
            observer.workspace_progress_interval(stage)
        });
        let domain = self.mount_domain().cloned();
        let retirement = self.retirement_observer();
        let launcher = self.launcher().clone();
        #[cfg(test)]
        let process_probe = self.process_probe();
        let physical = self.physical_phase()?;
        let producer = BootstrapLaunch::new_claimed_in_domain(
            reservation.clone(),
            resources.clone(),
            scope.clone(),
            claim,
            domain,
            active,
        )?
        .with_retirement_observer(retirement);
        #[cfg(test)]
        let producer = producer.with_process_probe(process_probe);
        let platform = launcher.platform()?;
        let (builder, initial) = process_owner::run(producer, platform, active).await?;
        physical.finish()?;
        let command = self.bind_initialized_root(builder, initial, scope, active)?;
        #[cfg(all(test, feature = "native-probe-observer"))]
        if let Some(bootstrap) = bootstrap {
            bootstrap.finish();
        }
        Ok(command)
    }
}

#[cfg(test)]
mod tests;
