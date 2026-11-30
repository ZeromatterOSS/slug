use std::cell::RefCell;

use slug_bzlmod_v2::GeneratedRepositoryOrderedEffectRef;
use slug_bzlmod_v2::RepositoryMaterializationKind;
use slug_bzlmod_v2::SourcePreparationNeeds;
use slug_loading_v2::ModuleRegistrationExpansionKey;

use super::*;
use crate::runtime::repository_io::RepositoryMaterializer;
use crate::runtime::repository_io::RepositorySessionToken;

include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../slug_analysis_v2/tests/starlark_rule/builtin_fixture/registered_sources/inputs.rs"
));

mod members {
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../slug_analysis_v2/tests/starlark_rule/builtin_fixture/registered_sources/members.rs"
    ));
}

pub(super) fn files(module: &str) -> impl Iterator<Item = (&'static str, &'static str)> {
    members::SOURCES
        .iter()
        .filter_map(move |&(repo, path, source)| (repo == module).then_some((path, source)))
}

/// One materializer owns the generated registration files across DICE revisions.
pub(super) struct RegisteredBuildFixture {
    dice: Arc<Dice>,
    workspace: NormalizedAbsolutePath,
    materializer: RepositoryMaterializer,
    token: RepositorySessionToken,
    generated: RefCell<GeneratedInputs>,
}

#[derive(Clone)]
struct GeneratedInputs {
    repositories: RepositoryMaterializationResultEpoch,
    paths: PathObservationEpoch,
}

impl RegisteredBuildFixture {
    pub(super) fn new(dice: Arc<Dice>) -> Self {
        let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
        let materializer = RepositoryMaterializer::new(workspace.dupe());
        let token = materializer.begin().unwrap();
        materializer.preflight_native(token, []).unwrap();
        let repositories = RepositoryMaterializationResultEpoch::new(workspace.dupe(), []).unwrap();
        Self {
            dice,
            workspace,
            materializer,
            token,
            generated: RefCell::new(GeneratedInputs {
                repositories,
                paths: PathObservationEpoch::empty(),
            }),
        }
    }

    pub(super) async fn transaction(
        &self,
        host_paths: PathObservationEpoch,
    ) -> dice::DiceTransaction {
        let mut generated = self.generated.borrow().clone();
        let mut transaction = build_root_transaction_with_inputs(
            &self.dice,
            merge_paths(&host_paths, &generated.paths),
            UserComputationData::default(),
            &[],
            Some(&generated.repositories),
        )
        .await;
        let repository_key = RepositoryMaterializationResultEpochKey {
            workspace: self.workspace.dupe(),
        };
        let local = transaction.compute(&repository_key).await.unwrap();
        let registration = ModuleRegistrationExpansionKey::toolchains(self.workspace.dupe());
        for _ in 0..16 {
            let need = match transaction.compute(&registration).await.unwrap() {
                PreparationOutcome::Complete(expansion) => {
                    expansion
                        .labels()
                        .expect("prepare local registration declarations");
                    self.generated.replace(generated);
                    return transaction;
                }
                PreparationOutcome::Need(need) => need,
            };
            let mut updater = transaction.into_updater();
            if let Some(paths) = need.path_observations() {
                assert_eq!(need, SourcePreparationNeeds::path(paths.dupe()));
                assert!(
                    paths.demands().iter().all(|demand| {
                        matches!(
                            demand.namespace(),
                            PathObservationNamespace::Materialization(_)
                        ) && generated.paths.get(demand).is_none()
                    }),
                    "registration fixture can observe only new generated paths: {paths:?}"
                );
                let observed = self
                    .materializer
                    .observe_native(self.token, paths.demands().iter().map(Dupe::dupe))
                    .unwrap();
                generated.paths = merge_paths(&generated.paths, &observed);
                let epoch = merge_paths(&host_paths, &generated.paths);
                updater
                    .changed_to(slug_workspace_v2::path_observation_shards(&epoch))
                    .unwrap();
                updater
                    .changed_to([(PathObservationEpochKey, epoch)])
                    .unwrap();
            } else {
                let mut requests = need.repository_materializations().values();
                assert_eq!(
                    requests.len(),
                    1,
                    "expected one generated repository: {need:?}"
                );
                let request = requests.next().unwrap();
                assert_eq!(
                    need,
                    SourcePreparationNeeds::repository(request.as_ref().clone())
                );
                assert!(
                    matches!(&request.kind, RepositoryMaterializationKind::GeneratedFileEffects(plan)
                    if plan.ordered_effects().all(|effect| matches!(effect, GeneratedRepositoryOrderedEffectRef::File(_))))
                );
                generated.repositories = self
                    .materializer
                    .materialize_native(
                        self.token,
                        request.dupe(),
                        RepositoryMaterializationGeneration(1),
                    )
                    .unwrap();
                let repositories = RepositoryMaterializationResultEpoch::new(
                    self.workspace.dupe(),
                    local
                        .borrowed_entries(&self.workspace, 128)
                        .unwrap()
                        .filter(|entry| {
                            matches!(
                                &entry.request.kind,
                                RepositoryMaterializationKind::Local { .. }
                            )
                        })
                        .chain(
                            generated
                                .repositories
                                .borrowed_entries(&self.workspace, 128)
                                .unwrap(),
                        )
                        .cloned(),
                )
                .unwrap();
                updater
                    .changed_to([(repository_key.clone(), repositories)])
                    .unwrap();
            }
            transaction = updater.commit().await;
        }
        panic!("generated registration fixture did not converge");
    }
}

fn merge_paths(left: &PathObservationEpoch, right: &PathObservationEpoch) -> PathObservationEpoch {
    PathObservationEpoch::from_shared(
        left.observations()
            .iter()
            .chain(right.observations().iter())
            .map(|(demand, result)| (demand.dupe(), result.dupe())),
    )
    .unwrap()
}
