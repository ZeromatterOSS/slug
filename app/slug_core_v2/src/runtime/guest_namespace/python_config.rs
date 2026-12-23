//! The config extension and the platforms license load are independent
//! branches of the same root. Authenticate both, dispatch the whole request
//! once, and wait for the root to offer the next step.
use slug_bzlmod_v2::NeedRepositoryEnvironmentNames;
use slug_bzlmod_v2::RepositoryEnvironmentNameFrontier;
use slug_workspace_v2::NeedPathObservations;

use super::*;

const CONFIG: &str = "rules_python_config.bzl";
// rules_python 1.7.0 python/private/internal_config_repo.bzl:99-145.
// The declared name gates the invocation. The dynamic getenv is checked
// after the invocation returns, which can be after the last file barrier.
const NAMES: [&str; 2] = [
    "RULES_PYTHON_ENABLE_PIPSTAR",
    "RULES_PYTHON_DEPRECATION_WARNINGS",
];

type ResultOf<T> = Result<T, NativeDemandSessionError>;

fn defaults(command: &NativeDemandCommand<'_>, observed: usize) -> ResultOf<()> {
    if !rule_environment::absent_prefix(
        &NAMES,
        &command.inputs.request.repository_environment,
        &command.repository_environment_frontier,
        observed,
    ) {
        return Err(refused("unexpected_python_config_environment"));
    }
    Ok(())
}

fn join(
    left: SourcePreparationNeeds,
    right: &SourcePreparationNeeds,
) -> ResultOf<SourcePreparationNeeds> {
    left.try_union(right)
        .map_err(|_| refused("conflicting_python_config_request"))
}

fn companions(
    license: &RepositoryMaterializationRequest,
    paths: &NeedPathObservations,
) -> ResultOf<SourcePreparationNeeds> {
    join(
        SourcePreparationNeeds::repository(license.clone()),
        &SourcePreparationNeeds::path(paths.clone()),
    )
}

fn paths<'a>(
    command: &NativeDemandCommand<'_>,
    need: &'a SourcePreparationNeeds,
) -> ResultOf<&'a NeedPathObservations> {
    need.path_observations()
        .filter(|paths| {
            paths
                .demands()
                .iter()
                .all(|key| command.path_observations.get(key).is_none())
        })
        .ok_or_else(|| refused("missing_fresh_python_config_paths"))
}

pub(super) async fn prepare(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    need: &SourcePreparationNeeds,
    demand: &Arc<RepositoryWorkspaceReservationDemand>,
) -> ResultOf<Grant> {
    let paths = paths(command, need)?;
    let license = need
        .repository_materializations()
        .values()
        .next()
        .ok_or_else(|| refused("missing_license"))?;
    if paths.demands().len() != 2
        || *need
            != join(
                SourcePreparationNeeds::repository_workspace_reservation(demand.clone()),
                &companions(license, paths)?,
            )?
    {
        return Err(refused("changed_python_config_frontier"));
    }
    defaults(command, 0)?;
    next_repository::admit_license(tx, command, license).await?;
    host_reservation::verify_python_config(tx, command, demand).await?;
    Ok(Grant::PythonReservation(license.clone()))
}

enum License {
    Pending(Arc<RepositoryMaterializationRequest>, NeedPathObservations),
    Issued(registry_read::Issued),
}

pub(super) struct Run {
    writer: Writer,
    file: PathObservationDemand,
    license: License,
    observed: usize,
}

fn environment(
    workspace: &NormalizedAbsolutePath,
    name: &str,
    paths: Option<&NeedPathObservations>,
) -> ResultOf<SourcePreparationNeeds> {
    let names = RepositoryEnvironmentNameFrontier::from_unsorted([name.into()]);
    let request = NeedRepositoryEnvironmentNames::new(workspace.clone(), names)
        .map_err(|_| refused("invalid_python_config_name"))?;
    let expected = SourcePreparationNeeds::environment(request);
    if let Some(paths) = paths {
        join(expected, &SourcePreparationNeeds::path(paths.clone()))
    } else {
        Ok(expected)
    }
}

fn next_name(observed: usize, records: usize) -> ResultOf<Option<&'static str>> {
    match (observed, records) {
        (0, 0) => Ok(Some(NAMES[0])),
        (1, 0..=4) => Ok(None),
        (1, 5) => Ok(Some(NAMES[1])),
        (2, 5) => Ok(None),
        _ => Err(refused("unexpected_python_config_order")),
    }
}

impl Run {
    pub(super) fn reserve(
        command: &mut NativeDemandCommand<'_>,
        need: &SourcePreparationNeeds,
        demand: &Arc<RepositoryWorkspaceReservationDemand>,
        request: Arc<RepositoryMaterializationRequest>,
    ) -> ResultOf<Self> {
        let paths = paths(command, need)?;
        let others = companions(&request, paths)?;
        let writer = Writer::reserve_python_config(command, need, demand, &others)?;
        let file = writer.pending_file(command, locked_query::PYTHON_CONFIG_REPO, 0, CONFIG)?;
        Ok(Self {
            writer,
            file,
            license: License::Pending(request, paths.clone()),
            observed: 0,
        })
    }

    pub(super) fn receipt(&self) -> locked_query::FileReceipt {
        self.writer.receipt()
    }

    pub(super) async fn observe(
        &self,
        tx: &mut dice::DiceTransaction,
        command: &NativeDemandCommand<'_>,
        need: &SourcePreparationNeeds,
    ) -> ResultOf<Grant> {
        defaults(command, self.observed)?;
        if !self.writer.materialized {
            eprintln!(
                "SLUG_LOCKED_PYTHON_CONFIG records={} observed={} environment={} operations={} materializations={} paths={}",
                self.writer.receipt().records,
                self.observed,
                need.repository_environment().map_or(0, |e| e.names().len()),
                need.workspace_operations().len(),
                need.repository_materializations().len(),
                need.path_observations().map_or(0, |p| p.demands().len()),
            );
        }
        let license = match &self.license {
            License::Issued(license) => license,
            License::Pending(request, original) => {
                let expected = environment(
                    command.runtime.repository_materializer.workspace(),
                    NAMES[0],
                    Some(original),
                )?;
                if paths(command, need)? != original
                    || *need
                        != join(
                            SourcePreparationNeeds::repository(request.as_ref().clone()),
                            &expected,
                        )?
                {
                    return Err(refused("changed_license_frontier"));
                }
                next_repository::admit_license(tx, command, request).await?;
                return Ok(Grant::PythonArchive);
            }
        };
        if !self.writer.materialized {
            return Ok(Grant::None);
        }
        self.writer.check_stop(need)?;
        if !license.license_ready(command)? || command.path_observations.get(&self.file).is_none() {
            if need.only_path_observations().is_none() {
                next_repository::report_frontier(need, "PYTHON_CONFIG_PENDING")?;
                return Err(refused("missing_python_config_reads"));
            }
            return Ok(Grant::None);
        }
        self.verify_files(tx, command).await?;
        next_repository::report_frontier(need, "PYTHON_CONFIG")?;
        Ok(Grant::PythonComplete)
    }

    // Recheck the sealed generations in the transaction that reached the
    // stopping point, including when the root returned a terminal result.
    pub(super) async fn recheck(
        &self,
        tx: &mut dice::DiceTransaction,
        command: &NativeDemandCommand<'_>,
        need: Option<&SourcePreparationNeeds>,
    ) -> ResultOf<()> {
        defaults(command, NAMES.len())?;
        let License::Issued(license) = &self.license else {
            return Err(refused("unissued_python_license"));
        };
        if let Some(need) = need {
            self.writer.check_stop(need)?;
        }
        license.verify(command)?;
        self.verify_files(tx, command).await
    }

    async fn verify_files(
        &self,
        tx: &mut dice::DiceTransaction,
        command: &NativeDemandCommand<'_>,
    ) -> ResultOf<()> {
        let file = file_writer::issued_file(command, &self.writer.reservation, CONFIG)?;
        if file != self.file || self.observed != NAMES.len() {
            return Err(refused("changed_python_config_file"));
        }
        let Some(PathObservationResult::FileBytes(PathOperationResult::Present(bytes))) =
            command.path_observations.get(&file).map(Arc::as_ref)
        else {
            return Err(refused("missing_python_config_file"));
        };
        locked_query::verify_python_config_file(0, CONFIG, bytes).map_err(refused)?;
        platform_load::verify_license(tx, command).await
    }

    pub(super) fn paths(
        &mut self,
        command: &NativeDemandCommand<'_>,
        need: &SourcePreparationNeeds,
    ) -> ResultOf<()> {
        match &mut self.license {
            License::Issued(issued) if self.writer.materialized => issued.observe(command, need),
            _ => Err(refused("early_python_config_paths")),
        }
    }

    pub(super) fn advance(
        &mut self,
        command: &mut NativeDemandCommand<'_>,
        need: &SourcePreparationNeeds,
        grant: Grant,
    ) -> ResultOf<()> {
        defaults(command, self.observed)?;
        if let License::Pending(request, _) = &self.license {
            if !matches!(grant, Grant::PythonArchive)
                || need.repository_materializations().get(&request.id) != Some(request)
                || command.progress_admitted_needs(need, false)?
                    != NativeDemandProgress::Repositories
            {
                return Err(refused("unexpected_license_progress"));
            }
            self.license = License::Issued(registry_read::Issued::new(command, request)?);
            next_repository::report_registry(Profile::RulesLicense);
            return defaults(command, 0);
        }
        if self.writer.materialized || !matches!(grant, Grant::None) {
            return Err(refused("late_python_config_progress"));
        }
        let paths = need
            .path_observations()
            .map(|_| paths(command, need))
            .transpose()?;
        let records = self.writer.receipt().records;
        if let Some(name) = next_name(self.observed, records)? {
            if *need
                != environment(
                    command.runtime.repository_materializer.workspace(),
                    name,
                    paths,
                )?
                || command.progress_admitted_needs(need, false)?
                    != NativeDemandProgress::Environment
            {
                return Err(refused("unexpected_python_config_name"));
            }
            self.observed += 1;
            return defaults(command, self.observed);
        }
        if let Some(paths) = paths {
            self.writer.advance_python_config(
                command,
                need,
                &SourcePreparationNeeds::path(paths.clone()),
            )?;
        } else {
            self.writer.advance(command, need)?;
        }
        Ok(())
    }
}

#[test]
fn locked_python_config_distinguishes_declared_and_dynamic_names_around_writes() {
    assert_eq!(next_name(0, 0).unwrap(), Some(NAMES[0]));
    for count in 0..5 {
        assert_eq!(next_name(1, count).unwrap(), None);
        assert!(next_name(2, count).is_err());
        assert!(next_name(0, count + 1).is_err());
    }
    assert_eq!(next_name(1, 5).unwrap(), Some(NAMES[1]));
    assert_eq!(next_name(2, 5).unwrap(), None);
    assert!(next_name(2, 6).is_err());
    assert!(next_name(3, 5).is_err());
}

#[test]
fn locked_python_config_environment_binds_the_full_request_and_both_absences() {
    use slug_bzlmod_v2::RepositoryEnvironmentEntry;
    use slug_bzlmod_v2::RepositoryEnvironmentSnapshot;
    let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
    let paths = NeedPathObservations::singleton(PathObservationDemand::new(
        PathObservationNamespace::Host,
        workspace.clone(),
        PathObservationOperation::Lstat,
    ));
    let request = environment(&workspace, NAMES[0], Some(&paths)).unwrap();
    assert_ne!(
        request,
        environment(&workspace, NAMES[1], Some(&paths)).unwrap()
    );
    assert_ne!(request, environment(&workspace, NAMES[0], None).unwrap());
    assert_ne!(
        request,
        environment(
            &NormalizedAbsolutePath::new("/another").unwrap(),
            NAMES[0],
            Some(&paths)
        )
        .unwrap()
    );
    let empty = RepositoryEnvironmentSnapshot::empty();
    for count in 0..=NAMES.len() {
        let known = RepositoryEnvironmentNameFrontier::from_unsorted(
            NAMES[..count].iter().map(|name| (*name).into()),
        );
        assert!(rule_environment::absent_prefix(
            &NAMES, &empty, &known, count
        ));
        for name in NAMES {
            let supplied = RepositoryEnvironmentSnapshot::from_canonical(vec![
                RepositoryEnvironmentEntry::new(name, "0"),
            ])
            .unwrap();
            assert!(!rule_environment::absent_prefix(
                &NAMES, &supplied, &known, count
            ));
        }
    }
}
