//! Final capture and freshness under the one command; outer slots pin successes
//! through restoration even if a later capture or post-capture check refuses.
use super::*;

pub(super) struct Completion<'a, 'request> {
    pub(super) mode: &'a PreparationMode,
    pub(super) key: &'a SelectedExtensionToolSourcesKey,
    pub(super) plan: &'a ObservedSelectedExtensionToolSourceRequests,
    pub(super) runtime_plan: Option<&'a slug_loading_v2::ObservedRuntimeSourceRequests>,
    pub(super) runtime_profile: Option<slug_loading_v2::ObservedRuntimeSourceProfile>,
    pub(super) namespace_facts: Option<slug_loading_v2::ObservedGuestNamespaceFacts>,
    pub(super) data_plan: Option<&'a slug_loading_v2::ObservedSelectedDataLabelRequests>,
    pub(super) catalog: &'a declarations::Catalog,
    pub(super) runtime_catalog: Option<&'a runtime_sources::catalogue::Catalogue>,
    pub(super) data_catalog: Option<&'a selected_label_data::catalogue::Catalogue>,
    pub(super) certificate: ObservedSelectedExtensionToolSources,
    pub(super) selected: NativeDemandTerminalSelection,
    pub(super) owner:
        Option<&'a super::super::super::source_preparation::OwnerAuthorization<'request>>,
    pub(super) deadline: Instant,
    #[cfg(test)]
    pub(super) hook: Option<&'a dyn Fn(ToolPhase<'_>) -> Result<(), NativeDemandSessionError>>,
}
impl Completion<'_, '_> {
    fn verify_frontiers(
        &self,
        command: &NativeDemandCommand<'_>,
        reachable: &SelectedWorkspaceDemands,
    ) -> Result<(), NativeDemandSessionError> {
        let Some(profile) = self.runtime_profile.as_ref() else {
            return verify_final(
                command,
                self.key,
                self.plan,
                &self.certificate,
                reachable,
                self.catalog,
                self.deadline,
            );
        };
        let runtime_key = match self.mode {
            PreparationMode::Runtime { key, .. }
            | PreparationMode::Namespace {
                runtime_key: key, ..
            } => key,
            PreparationMode::Tools => unreachable!("runtime profile requires a runtime mode"),
        };
        let runtime_plan = self.runtime_plan.expect("current runtime plan");
        let runtime_catalog = self.runtime_catalog.expect("current runtime catalogue");
        // The full runtime epoch must include the exact selected tool epoch.
        // Each additional family retains its own authority validation even
        // when the richest frontier supplies the shared physical reads.
        if profile.tool_sources() != &self.certificate
            || !covers(profile.observations(), self.certificate.observations())
        {
            return Err(refusal("runtime frontier does not cover selected tools"));
        }
        let Some(data_plan) = self.data_plan else {
            return runtime_sources::prepare::verify_final(
                command,
                runtime_key,
                runtime_plan,
                profile,
                reachable,
                self.catalog,
                runtime_catalog,
                self.deadline,
            );
        };
        let data = self
            .namespace_facts
            .as_ref()
            .and_then(|facts| facts.data_sources())
            .ok_or_else(|| refusal("missing normal data sources"))?;
        if data.profile() != profile || !covers(data.observations(), profile.observations()) {
            return Err(refusal("data frontier does not cover the runtime profile"));
        }
        let validate_runtime = || {
            runtime_sources::validate_final(
                command,
                runtime_key,
                runtime_plan,
                profile,
                reachable,
                self.deadline,
            )
        };
        validate_runtime()?;
        selected_label_data::prepare::verify_final(
            command,
            runtime_key,
            data_plan,
            data,
            reachable,
            self.catalog,
            runtime_catalog,
            self.data_catalog.expect("current data catalogue"),
            self.deadline,
        )?;
        validate_runtime()
    }

    fn verify_current(
        &self,
        command: &NativeDemandCommand<'_>,
    ) -> Result<(), NativeDemandSessionError> {
        let reachable = self.selected.sidecars().demands();
        if let (PreparationMode::Namespace { key, .. }, Some(facts)) =
            (self.mode, &self.namespace_facts)
        {
            guest_namespace::validate(command, key, facts, self.runtime_profile.as_ref().unwrap())?;
        }
        validate_final(
            command,
            self.key,
            self.plan,
            &self.certificate,
            reachable,
            self.deadline,
        )?;
        super::super::super::source_preparation::attempt::verify(
            command,
            self.owner,
            reachable,
            self.deadline,
        )?;
        self.verify_frontiers(command, reachable)
    }

    pub(super) fn complete(
        self,
        runtime: &WorkspaceRuntime,
        command: &NativeDemandCommand<'_>,
        stages: &mut setup::Stages,
    ) -> Result<PreparedLease, NativeDemandSessionError> {
        #[cfg(test)]
        if let Some(hook) = self.hook {
            hook(ToolPhase::BeforeCapture)?;
        }
        let started = Instant::now();
        let mut phases = [0u128; 7];
        let mut digest_work = [[0; 6]; 8];
        digest_work[0] = input_image::pinned_digest_work();
        self.verify_current(command)?;
        let reachable = self.selected.sidecars().demands();

        phases[0] = started.elapsed().as_micros();
        digest_work[1] = input_image::pinned_digest_work();
        let mut image_for_role = [None; 3];
        for (index, source) in self.certificate.sources().enumerate() {
            let Some(metadata) = source.label_metadata() else {
                continue;
            };
            let earlier =
                self.certificate
                    .sources()
                    .take(index)
                    .enumerate()
                    .find(|(_, earlier)| {
                        earlier
                            .label_metadata()
                            .is_some_and(|earlier| earlier.image() == metadata.image())
                    });
            if let Some((earlier, _)) = earlier {
                image_for_role[index] = image_for_role[earlier];
                continue;
            }
            let reused = stages.previous_images.iter().flatten().find(|captured| {
                captured.with_read_root(|_, previous| previous == metadata.image())
            });
            stages.images[index] = Some(match reused {
                Some(image) => image.dupe(),
                None => self.catalog.capture(
                    command,
                    index,
                    metadata.image().dupe(),
                    stages.image_stages[index]
                        .as_mut()
                        .expect("prepared image stage"),
                    self.deadline,
                    #[cfg(test)]
                    Some(&|path| {
                        self.hook
                            .map_or(Ok(()), |hook| hook(ToolPhase::CaptureActivity(path)))
                            .is_ok()
                    }),
                )?,
            });
            stages.image_stages[index].take();
            image_for_role[index] = Some(index);
        }
        phases[1] = started.elapsed().as_micros();
        digest_work[2] = input_image::pinned_digest_work();
        let scratch = stages
            .scratch
            .as_mut()
            .expect("prepared scratch stage")
            .capture_retaining(
                command,
                self.key.checkpoint(),
                self.certificate.prefix().dupe(),
                reachable,
                self.deadline,
            )?;
        stages.captured_scratch = Some(scratch);
        let tools = stages
            .owner_credit
            .take()
            .expect("tool owner credit")
            .freeze_preserving(CertifiedToolInputOwner {
                certificate: self.certificate.dupe(),
                scratch: stages.captured_scratch.as_ref().unwrap().dupe(),
                images: std::array::from_fn(|i| stages.images[i].as_ref().map(Dupe::dupe)),
                image_for_role,
                unused_stages: std::mem::replace(
                    &mut stages.image_stages,
                    std::array::from_fn(|_| None),
                ),
            });
        let tools = match tools {
            Ok(block) => CertifiedSelectedToolInputsLease(block),
            Err((error, partial, credit)) => {
                stages.failed_tools = Some(partial);
                stages.owner_credit = Some(credit);
                return Err(image_failure(error));
            }
        };
        stages.tools = Some(tools.dupe());
        phases[2] = started.elapsed().as_micros();
        digest_work[3] = input_image::pinned_digest_work();
        if let Some(profile) = &self.runtime_profile {
            stages.runtime_storage.as_mut().unwrap().capture(
                command,
                profile,
                self.runtime_catalog.unwrap(),
                &tools,
            )?;
        }
        phases[3] = started.elapsed().as_micros();
        digest_work[4] = input_image::pinned_digest_work();
        let data = self
            .namespace_facts
            .as_ref()
            .and_then(|facts| facts.data_sources());
        if let Some(data) = data {
            stages.data_storage.as_mut().unwrap().capture(
                command,
                data,
                self.data_catalog.expect("current data catalogue"),
            )?;
        }
        #[cfg(test)]
        if let Some(hook) = self.hook {
            hook(ToolPhase::AfterCapture)?;
        }
        phases[4] = started.elapsed().as_micros();
        digest_work[5] = input_image::pinned_digest_work();
        // A complete fresh observation of the richest admitted frontier covers
        // every captured family. Private partial stages survive any refusal.
        self.verify_current(command).map_err(|error| {
            // The tool frontier includes these prefix rows. Preserve the
            // post-capture stale-input classification when they fail first.
            if selected_scratch_source::is_stale_source(&error) {
                NativeDemandSessionError::InputImage(
                    input_image::InputImageCaptureError::StaleSource,
                )
            } else {
                error
            }
        })?;
        phases[5] = started.elapsed().as_micros();
        digest_work[6] = input_image::pinned_digest_work();
        let data_lease = data
            .map(|data| stages.data_storage.as_mut().unwrap().finish(data.dupe()))
            .transpose()?;
        stages.data = data_lease.as_ref().map(Dupe::dupe);
        let (_, _, terminal) = self.selected.sidecars.into_parts();
        terminal
            .reset_to_idle()
            .map_err(NativeDemandSessionError::Effect)?;
        let result = if let Some(profile) = self.runtime_profile {
            let sources = stages
                .runtime_storage
                .as_mut()
                .expect("runtime prepared storage")
                .finish(profile, tools)?;
            stages.runtime = Some(sources.dupe());
            if let Some(facts) = self.namespace_facts {
                guest_namespace::finish_retaining(
                    facts,
                    sources,
                    data_lease,
                    stages
                        .namespace_capture
                        .as_mut()
                        .expect("namespace owner credit"),
                    runtime.image_resources.descriptor_budget(),
                )
                .map(PreparedLease::Namespace)
            } else {
                Ok(PreparedLease::Runtime(sources))
            }
        } else {
            Ok(PreparedLease::Tools(tools))
        };
        phases[6] = started.elapsed().as_micros();
        digest_work[7] = input_image::pinned_digest_work();
        eprintln!("PINNED_SELECTED_CAPTURE phases_us={phases:?}");
        let deltas: [[u64; 6]; 7] = std::array::from_fn(|phase| {
            std::array::from_fn(|index| digest_work[phase + 1][index] - digest_work[phase][index])
        });
        eprintln!("PINNED_IMAGE_DIGEST_WORK {deltas:?}");
        result
    }
}

fn covers(frontier: &PathObservationEpoch, included: &PathObservationEpoch) -> bool {
    included
        .observations()
        .iter()
        .all(|(demand, expected)| frontier.get(demand) == Some(expected))
}
