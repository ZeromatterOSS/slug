/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file.
 */

use std::fmt;
use std::mem::size_of;
use std::mem::size_of_val;
use std::sync::Arc;
use std::sync::OnceLock;

use allocative::Allocative;
use async_trait::async_trait;
use compact_str::CompactString;
use dice::DiceComputations;
use dice::Key;
use dice_futures::cancellation::CancellationContext;
use dupe::Dupe;
use slug_bzlmod_v2::HostGeneratedRepositoryMappingEntries;
use slug_bzlmod_v2::HostModuleExtensionUsageScope;
use slug_bzlmod_v2::HostSelectedExtensionDefinitionImport;
use slug_bzlmod_v2::HostSelectedExtensionDefinitionOverride;
use slug_bzlmod_v2::HostSelectedExtensionOwner;
use slug_bzlmod_v2::HostSelectedExtensionOwnerKind;
use slug_bzlmod_v2::ModuleExtensionRepositorySelection;
use slug_bzlmod_v2::SourcePreparationOutcome;
use slug_identity_v2::ApparentRepoName;
use slug_identity_v2::CanonicalRepoName;
use slug_identity_v2::CheckedRepositoryMappingEntries;
use slug_workspace_v2::NormalizedAbsolutePath;
use slug_workspace_v2::PathObservationEpoch;
use starlark_map::small_map::SmallMap;
use starlark_map::small_set::SmallSet;

use crate::SelectedExtensionReplayMemo;
use crate::dependency_cycle::compute_guarded;
use crate::module_extension::HostSelectedExtensionOwnerPureError;
use crate::module_extension::HostSelectedExtensionOwnerPureKey;
use crate::module_extension::HostSelectedExtensionOwnerPureObservationError;
use crate::module_extension::HostSelectedExtensionOwnerPureObservationKey;
use crate::module_extension::HostSelectedExtensionOwnerPureResult;
use crate::module_extension_innate_repository::HostPureInnateRepositoryOwnerError;
use crate::module_extension_innate_repository::HostPureInnateRepositoryOwnerKey;
use crate::module_extension_innate_repository::HostPureInnateRepositoryOwnerObservationError;
use crate::module_extension_innate_repository::HostPureInnateRepositoryOwnerObservationKey;
use crate::module_extension_innate_repository::HostPureInnateRepositoryOwnerResult;
use crate::module_extension_repository_instantiation::HostInstantiateModuleExtensionRequestError;
use crate::module_extension_repository_instantiation::HostInstantiatedInnateRepositoryOwner;
use crate::module_extension_repository_instantiation::HostInstantiatedModuleExtensionRepositories;
use crate::module_extension_repository_instantiation::HostInstantiatedModuleExtensionRepositoriesError;
use crate::module_extension_repository_instantiation::HostInstantiatedModuleExtensionRepositoriesForRequest;
use crate::module_extension_repository_instantiation::HostInstantiatedModuleExtensionRepositoriesKey;
use crate::module_extension_repository_instantiation::HostInstantiatedModuleExtensionRepositoriesObservationError;
use crate::module_extension_repository_instantiation::HostInstantiatedModuleExtensionRepositoriesObservationKey;
use crate::module_extension_repository_instantiation::HostInstantiatedModuleExtensionRepository;
use crate::module_extension_repository_instantiation::instantiate_innate_request;
use crate::module_extension_repository_instantiation::instantiate_request;

#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub struct HostValidatedGeneratedRepositorySpecs {
    predecessor: Arc<HostInstantiatedModuleExtensionRepositories>,
}
struct GeneratedSpecIter<'a> {
    extensions: &'a [HostInstantiatedModuleExtensionRepositoriesForRequest],
    extension: usize,
    repository: usize,
    remaining: usize,
}
#[doc(hidden)]
#[derive(Debug, Clone, Copy)]
pub struct HostGeneratedRepositoryMapping<'a> {
    context_repo: &'a CanonicalRepoName,
    entries: &'a HostGeneratedRepositoryMappingEntries,
}

impl<'a> HostGeneratedRepositoryMapping<'a> {
    pub fn context_repo(&self) -> &'a CanonicalRepoName {
        self.context_repo
    }

    pub fn entries(&self) -> &'a SmallMap<ApparentRepoName, CanonicalRepoName> {
        self.entries.as_ref()
    }

    pub(crate) fn entries_owner(&self) -> &'a HostGeneratedRepositoryMappingEntries {
        self.entries
    }
}

#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub struct HostSelectedExtensionOwnerCertificate {
    kind: PrivateOwnerCertificate,
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
enum PrivateOwnerCertificate {
    ModuleExtension {
        pure: Arc<HostSelectedExtensionOwnerPureResult>,
        instantiated: HostInstantiatedModuleExtensionRepositoriesForRequest,
    },
    InnateRepositoryRule {
        pure: Arc<HostPureInnateRepositoryOwnerResult>,
        instantiated: HostInstantiatedInnateRepositoryOwner,
    },
}

impl HostSelectedExtensionOwnerCertificate {
    fn repositories_and_mapping(
        &self,
    ) -> (
        &[HostInstantiatedModuleExtensionRepository],
        &HostGeneratedRepositoryMappingEntries,
    ) {
        match &self.kind {
            PrivateOwnerCertificate::ModuleExtension { instantiated, .. } => {
                (instantiated.parts().1, instantiated.mapping_entries())
            }
            PrivateOwnerCertificate::InnateRepositoryRule { instantiated, .. } => {
                (instantiated.parts().1, instantiated.mapping_entries())
            }
        }
    }

    pub fn iter(
        &self,
    ) -> impl ExactSizeIterator<
        Item = (
            &CanonicalRepoName,
            &slug_bzlmod_v2::RepoSpec,
            &str,
            HostGeneratedRepositoryMapping<'_>,
        ),
    > {
        let (repositories, mapping) = self.repositories_and_mapping();
        repositories.iter().map(move |repository| {
            let (canonical, spec) = repository.spec_parts();
            (
                canonical,
                spec,
                repository.generated_name(),
                HostGeneratedRepositoryMapping {
                    context_repo: canonical,
                    entries: mapping,
                },
            )
        })
    }

    pub(crate) fn repository(
        &self,
        ordinal: usize,
    ) -> Option<&HostInstantiatedModuleExtensionRepository> {
        self.repositories_and_mapping().0.get(ordinal)
    }
}
#[doc(hidden)]
#[rustfmt::skip]
#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub struct HostSelectedExtensionOwnerCertificateError(pub(crate) PrivateOwnerCertificateError);
#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub(crate) enum PrivateOwnerCertificateError {
    Pure(HostSelectedExtensionOwnerPureError),
    InnatePure(HostPureInnateRepositoryOwnerError),
    Compute(CompactString),
    Instantiation {
        pure: Arc<HostSelectedExtensionOwnerPureResult>,
        error: HostInstantiateModuleExtensionRequestError,
    },
    InnateInstantiation {
        pure: Arc<HostPureInnateRepositoryOwnerResult>,
        error: HostInstantiateModuleExtensionRequestError,
    },
    Validation {
        pure: Arc<HostSelectedExtensionOwnerPureResult>,
        instantiated: HostInstantiatedModuleExtensionRepositoriesForRequest,
        error: HostValidateModuleExtensionRequestError,
    },
    InnateValidation {
        pure: Arc<HostPureInnateRepositoryOwnerResult>,
        instantiated: HostInstantiatedInnateRepositoryOwner,
        error: HostValidateModuleExtensionRequestError,
    },
}
#[rustfmt::skip]
impl fmt::Display for HostSelectedExtensionOwnerCertificateError { fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { write!(f, "{self:?}") } }
impl std::error::Error for HostSelectedExtensionOwnerCertificateError {}
#[doc(hidden)]
#[rustfmt::skip]
#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
pub struct HostSelectedExtensionOwnerCertificateKey { workspace: NormalizedAbsolutePath, owner: Arc<HostSelectedExtensionOwner> }
#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
pub struct HostSelectedExtensionOwnerCertificateObservationKey(
    HostSelectedExtensionOwnerCertificateKey,
);
#[rustfmt::skip]
impl HostSelectedExtensionOwnerCertificateKey { pub fn new(workspace: NormalizedAbsolutePath, owner: Arc<HostSelectedExtensionOwner>) -> Self { Self { workspace, owner } } }
#[rustfmt::skip]
impl HostSelectedExtensionOwnerCertificateObservationKey { pub fn new(workspace: NormalizedAbsolutePath, owner: Arc<HostSelectedExtensionOwner>) -> Self { Self(HostSelectedExtensionOwnerCertificateKey::new(workspace, owner)) } }
#[rustfmt::skip]
impl fmt::Display for HostSelectedExtensionOwnerCertificateKey { fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { write!(f, "host-selected-extension-owner-certificate:{}:{:?}", self.workspace, self.owner) } }
#[rustfmt::skip]
impl fmt::Display for HostSelectedExtensionOwnerCertificateObservationKey { fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { write!(f, "observed-{}", self.0) } }
pub(crate) type OwnerCertificateResult =
    Arc<Result<HostSelectedExtensionOwnerCertificate, HostSelectedExtensionOwnerCertificateError>>;

fn replay_certificate_retained_bytes(result: &OwnerCertificateResult) -> Option<usize> {
    let Ok(HostSelectedExtensionOwnerCertificate {
        kind: PrivateOwnerCertificate::ModuleExtension { pure, instantiated },
    }) = result.as_ref()
    else {
        return None;
    };
    let (request, repositories) = instantiated.parts();
    let mapping = instantiated.mapping_entries().as_ref();
    type MappingEntry = (ApparentRepoName, CanonicalRepoName);
    // Include the generated mapping's lazily allocated ordered view.
    let mapping_bytes = mapping.iter().try_fold(
        mapping.retained_storage_bytes_upper_bound()?,
        |bytes, (apparent, canonical)| {
            bytes
                .checked_add(size_of::<MappingEntry>())?
                .checked_add(apparent.retained_capacity_bytes().checked_mul(2)?)?
                .checked_add(canonical.retained_capacity_bytes())
        },
    )?;
    let repository_bytes =
        repositories
            .iter()
            .try_fold(size_of_val(repositories), |bytes, repository| {
                let (name, spec) = repository.spec_parts();
                bytes
                    .checked_add(name.retained_capacity_bytes())?
                    .checked_add(allocative::size_of_unique_allocated_data(repository))?
                    .checked_add(spec.workspace_retained_storage_bytes().ok()?)
            })?;
    // The pure clone and lowered call records share their transitive Arc
    // inputs with the exact pure result already owned by the replay memo.
    [
        5 * 3 * size_of::<usize>(), // Certificate, pure clone, mapping, ordered view, repositories.
        size_of_val(result.as_ref()),
        size_of_val(pure.as_ref()),
        size_of_val(mapping),
        size_of::<OnceLock<CheckedRepositoryMappingEntries>>(),
        allocative::size_of_unique_allocated_data(pure.as_ref()),
        allocative::size_of_unique_allocated_data(request),
        mapping_bytes,
        repository_bytes,
    ]
    .into_iter()
    .try_fold(0, usize::checked_add)
}

#[doc(hidden)]
#[rustfmt::skip]
#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub struct ObservedHostSelectedExtensionOwnerCertificate { result: OwnerCertificateResult, observations: PathObservationEpoch }
impl ObservedHostSelectedExtensionOwnerCertificate {
    pub fn result(&self) -> &OwnerCertificateResult {
        &self.result
    }
    pub fn observations(&self) -> &PathObservationEpoch {
        &self.observations
    }
}
#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub struct HostSelectedExtensionOwnerCertificateObservationError(
    PrivateOwnerCertificateObservationError,
);

impl HostSelectedExtensionOwnerCertificateObservationError {
    #[doc(hidden)]
    pub fn selected_frontier(&self) -> slug_bzlmod_v2::HostSelectedObservationFrontier {
        match &self.0 {
            PrivateOwnerCertificateObservationError::ModuleExtension(error) => {
                error.selected_frontier()
            }
            PrivateOwnerCertificateObservationError::InnateRepositoryRule(error) => {
                error.selected_frontier()
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
enum PrivateOwnerCertificateObservationError {
    ModuleExtension(HostSelectedExtensionOwnerPureObservationError),
    InnateRepositoryRule(HostPureInnateRepositoryOwnerObservationError),
}
#[derive(Clone, Copy)]
enum OwnerCertificateMode {
    Legacy,
    Observed,
}
type OwnerCertificateDriver = SourcePreparationOutcome<
    Result<
        (OwnerCertificateResult, PathObservationEpoch),
        HostSelectedExtensionOwnerCertificateObservationError,
    >,
>;
#[rustfmt::skip]
async fn compute_module_extension_certificate(ctx: &mut DiceComputations<'_>, key: &HostSelectedExtensionOwnerCertificateKey, mode: OwnerCertificateMode) -> OwnerCertificateDriver {
    let child = match mode {
        OwnerCertificateMode::Legacy => match compute_guarded(ctx, &HostSelectedExtensionOwnerPureKey::new(key.workspace.clone(), key.owner.clone())).await {
            Ok(SourcePreparationOutcome::Need(need)) => return SourcePreparationOutcome::Need(need),
            Ok(SourcePreparationOutcome::Complete(value)) => (value, PathObservationEpoch::empty()),
            Err(error) => return SourcePreparationOutcome::Complete(Ok((Arc::new(Err(HostSelectedExtensionOwnerCertificateError(PrivateOwnerCertificateError::Compute(error.to_string().into())))), PathObservationEpoch::empty()))),
        },
        OwnerCertificateMode::Observed => match compute_guarded(ctx, &HostSelectedExtensionOwnerPureObservationKey::new(key.workspace.clone(), key.owner.clone())).await {
            Ok(SourcePreparationOutcome::Need(need)) => return SourcePreparationOutcome::Need(need),
            Ok(SourcePreparationOutcome::Complete(Err(error))) => return SourcePreparationOutcome::Complete(Err(HostSelectedExtensionOwnerCertificateObservationError(PrivateOwnerCertificateObservationError::ModuleExtension(error)))),
            Ok(SourcePreparationOutcome::Complete(Ok(value))) => (value.result().dupe(), value.observations().dupe()),
            Err(error) => return SourcePreparationOutcome::Complete(Ok((Arc::new(Err(HostSelectedExtensionOwnerCertificateError(PrivateOwnerCertificateError::Compute(error.to_string().into())))), PathObservationEpoch::empty()))),
        },
    };
    let (pure_result, observations) = child;
    let pure = match pure_result.as_ref() {
        Ok(value) => value,
        Err(error) => return SourcePreparationOutcome::Complete(Ok((Arc::new(Err(HostSelectedExtensionOwnerCertificateError(PrivateOwnerCertificateError::Pure(error.clone())))), observations))),
    };
    let replay_memo = match mode {
        OwnerCertificateMode::Observed => ctx
            .per_transaction_data()
            .data
            .get::<SelectedExtensionReplayMemo>()
            .ok(),
        OwnerCertificateMode::Legacy => None,
    };
    if let Some(result) = replay_memo
        .and_then(|memo| memo.cached_certificate(&key.owner, &pure_result))
    {
        return SourcePreparationOutcome::Complete(Ok((result, observations)));
    }
    let pure = Arc::new(pure.clone());
    let mut instantiated = match instantiate_request(&pure.receipt) {
        Ok(value) => value,
        Err(error) => return SourcePreparationOutcome::Complete(Ok((Arc::new(Err(HostSelectedExtensionOwnerCertificateError(PrivateOwnerCertificateError::Instantiation { pure, error }))), observations))),
    };
    let result = match validate_request(&pure.receipt, &instantiated) {
        Ok(()) => {
            if let Some(memo) = replay_memo {
                instantiated.reuse_mapping_entries(|mapping| memo.shared_generated_mapping(mapping));
            }
            Ok(HostSelectedExtensionOwnerCertificate {
                kind: PrivateOwnerCertificate::ModuleExtension { pure, instantiated },
            })
        }
        Err(error) => Err(HostSelectedExtensionOwnerCertificateError(PrivateOwnerCertificateError::Validation { pure, instantiated, error })),
    };
    let result = Arc::new(result);
    if let Some(memo) = replay_memo.filter(|_| result.is_ok()) {
        memo.remember_certificate(&key.owner, &pure_result, &result, || {
            replay_certificate_retained_bytes(&result)
        });
    }
    SourcePreparationOutcome::Complete(Ok((result, observations)))
}

#[rustfmt::skip]
async fn compute_innate_certificate(ctx: &mut DiceComputations<'_>, key: &HostSelectedExtensionOwnerCertificateKey, mode: OwnerCertificateMode) -> OwnerCertificateDriver {
    let child = match mode {
        OwnerCertificateMode::Legacy => match compute_guarded(ctx, &HostPureInnateRepositoryOwnerKey::new(key.workspace.clone(), key.owner.clone())).await {
            Ok(SourcePreparationOutcome::Need(need)) => return SourcePreparationOutcome::Need(need),
            Ok(SourcePreparationOutcome::Complete(value)) => (value, PathObservationEpoch::empty()),
            Err(error) => return SourcePreparationOutcome::Complete(Ok((Arc::new(Err(HostSelectedExtensionOwnerCertificateError(PrivateOwnerCertificateError::Compute(error.to_string().into())))), PathObservationEpoch::empty()))),
        },
        OwnerCertificateMode::Observed => match compute_guarded(ctx, &HostPureInnateRepositoryOwnerObservationKey::new(key.workspace.clone(), key.owner.clone())).await {
            Ok(SourcePreparationOutcome::Need(need)) => return SourcePreparationOutcome::Need(need),
            Ok(SourcePreparationOutcome::Complete(Err(error))) => return SourcePreparationOutcome::Complete(Err(HostSelectedExtensionOwnerCertificateObservationError(PrivateOwnerCertificateObservationError::InnateRepositoryRule(error)))),
            Ok(SourcePreparationOutcome::Complete(Ok(value))) => (value.result().dupe(), value.observations().dupe()),
            Err(error) => return SourcePreparationOutcome::Complete(Ok((Arc::new(Err(HostSelectedExtensionOwnerCertificateError(PrivateOwnerCertificateError::Compute(error.to_string().into())))), PathObservationEpoch::empty()))),
        },
    };
    let (pure, observations) = child;
    let pure = match pure.as_ref() {
        Ok(value) => Arc::new(value.clone()),
        Err(error) => return SourcePreparationOutcome::Complete(Ok((Arc::new(Err(HostSelectedExtensionOwnerCertificateError(PrivateOwnerCertificateError::InnatePure(error.clone())))), observations))),
    };
    let instantiated = match instantiate_innate_request(pure.inputs.clone(), &pure.repository_rule_calls) {
        Ok(value) => value,
        Err(error) => return SourcePreparationOutcome::Complete(Ok((Arc::new(Err(HostSelectedExtensionOwnerCertificateError(PrivateOwnerCertificateError::InnateInstantiation { pure, error }))), observations))),
    };
    let result = match validate_innate_request(&pure, &instantiated) {
        Ok(()) => Ok(HostSelectedExtensionOwnerCertificate {
            kind: PrivateOwnerCertificate::InnateRepositoryRule { pure, instantiated },
        }),
        Err(error) => Err(HostSelectedExtensionOwnerCertificateError(PrivateOwnerCertificateError::InnateValidation { pure, instantiated, error })),
    };
    SourcePreparationOutcome::Complete(Ok((Arc::new(result), observations)))
}

#[rustfmt::skip]
async fn compute_owner_certificate(ctx: &mut DiceComputations<'_>, key: &HostSelectedExtensionOwnerCertificateKey, mode: OwnerCertificateMode) -> OwnerCertificateDriver {
    match key.owner.kind() {
        HostSelectedExtensionOwnerKind::ModuleExtension => compute_module_extension_certificate(ctx, key, mode).await,
        HostSelectedExtensionOwnerKind::InnateRepositoryRule => compute_innate_certificate(ctx, key, mode).await,
    }
}
#[async_trait]
#[rustfmt::skip]
impl Key for HostSelectedExtensionOwnerCertificateKey { type Value = SourcePreparationOutcome<OwnerCertificateResult>; async fn compute(&self, ctx: &mut DiceComputations, _: &CancellationContext) -> Self::Value { match compute_owner_certificate(ctx, self, OwnerCertificateMode::Legacy).await { SourcePreparationOutcome::Need(need) => SourcePreparationOutcome::Need(need), SourcePreparationOutcome::Complete(Ok((result, _))) => SourcePreparationOutcome::Complete(result), SourcePreparationOutcome::Complete(Err(_)) => unreachable!() } } fn equality(x: &Self::Value, y: &Self::Value) -> bool { x.complete_eq(y) } fn validity(value: &Self::Value) -> bool { value.is_complete() } }
#[async_trait]
#[rustfmt::skip]
impl Key for HostSelectedExtensionOwnerCertificateObservationKey { type Value = SourcePreparationOutcome<Result<ObservedHostSelectedExtensionOwnerCertificate, HostSelectedExtensionOwnerCertificateObservationError>>; async fn compute(&self, ctx: &mut DiceComputations, _: &CancellationContext) -> Self::Value { match compute_owner_certificate(ctx, &self.0, OwnerCertificateMode::Observed).await { SourcePreparationOutcome::Need(need) => SourcePreparationOutcome::Need(need), SourcePreparationOutcome::Complete(Err(error)) => SourcePreparationOutcome::Complete(Err(error)), SourcePreparationOutcome::Complete(Ok((result, observations))) => SourcePreparationOutcome::Complete(Ok(ObservedHostSelectedExtensionOwnerCertificate { result, observations })) } } fn equality(x: &Self::Value, y: &Self::Value) -> bool { x.complete_eq(y) } fn validity(value: &Self::Value) -> bool { value.is_complete() } }

impl HostValidatedGeneratedRepositorySpecs {
    pub fn iter(
        &self,
    ) -> impl ExactSizeIterator<
        Item = (
            &slug_identity_v2::CanonicalRepoName,
            &slug_bzlmod_v2::RepoSpec,
            &str,
            HostGeneratedRepositoryMapping<'_>,
        ),
    > {
        let extensions = self.predecessor.parts().1;
        GeneratedSpecIter {
            extensions,
            extension: 0,
            repository: 0,
            remaining: extensions
                .iter()
                .map(|extension| extension.parts().1.len())
                .sum(),
        }
    }
}

impl<'a> Iterator for GeneratedSpecIter<'a> {
    type Item = (
        &'a slug_identity_v2::CanonicalRepoName,
        &'a slug_bzlmod_v2::RepoSpec,
        &'a str,
        HostGeneratedRepositoryMapping<'a>,
    );

    fn next(&mut self) -> Option<Self::Item> {
        while let Some(extension) = self.extensions.get(self.extension) {
            if let Some(repository) = extension.parts().1.get(self.repository) {
                self.repository += 1;
                self.remaining -= 1;
                let (canonical_name, repo_spec) = repository.spec_parts();
                return Some((
                    canonical_name,
                    repo_spec,
                    repository.generated_name(),
                    HostGeneratedRepositoryMapping {
                        context_repo: canonical_name,
                        entries: extension.mapping_entries(),
                    },
                ));
            }
            self.extension += 1;
            self.repository = 0;
        }
        None
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.remaining, Some(self.remaining))
    }
}

impl ExactSizeIterator for GeneratedSpecIter<'_> {}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub(crate) enum PrivateValidationError {
    Instantiation(HostInstantiatedModuleExtensionRepositoriesError),
    InstantiationCompute(CompactString),
    Join {
        predecessor: Arc<HostInstantiatedModuleExtensionRepositories>,
        message: CompactString,
    },
    Validation {
        predecessor: Arc<HostInstantiatedModuleExtensionRepositories>,
        validated: usize,
        current: HostInstantiatedModuleExtensionRepositoriesForRequest,
        offender: HostModuleExtensionValidationOffender,
        error: HostModuleExtensionValidationError,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub(crate) enum HostModuleExtensionValidationOffender {
    Import(HostSelectedExtensionDefinitionImport),
    Override(HostSelectedExtensionDefinitionOverride),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Allocative)]
pub(crate) enum HostModuleExtensionValidationError {
    MissingImport,
    MissingOverride,
    InjectCollision,
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub(crate) enum HostValidateModuleExtensionRequestError {
    Join(CompactString),
    Validation {
        offender: HostModuleExtensionValidationOffender,
        error: HostModuleExtensionValidationError,
    },
}

#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub struct HostValidatedGeneratedRepositorySpecsError {
    inner: PrivateValidationError,
}

impl fmt::Display for HostValidatedGeneratedRepositorySpecsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self.inner)
    }
}

impl std::error::Error for HostValidatedGeneratedRepositorySpecsError {}

#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
pub struct HostValidatedModuleExtensionRepositoriesKey {
    workspace: NormalizedAbsolutePath,
    scope: HostModuleExtensionUsageScope,
}

#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
pub struct HostValidatedModuleExtensionRepositoriesObservationKey(
    HostValidatedModuleExtensionRepositoriesKey,
);

#[allow(dead_code)]
impl HostValidatedModuleExtensionRepositoriesObservationKey {
    pub fn new(workspace: NormalizedAbsolutePath) -> Self {
        Self::new_with_scope(workspace, HostModuleExtensionUsageScope::AllSelected)
    }

    pub fn new_with_scope(
        workspace: NormalizedAbsolutePath,
        scope: HostModuleExtensionUsageScope,
    ) -> Self {
        Self(HostValidatedModuleExtensionRepositoriesKey::new_with_scope(
            workspace, scope,
        ))
    }
}

#[rustfmt::skip]
impl fmt::Display for HostValidatedModuleExtensionRepositoriesObservationKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { write!(f, "observed-{}", self.0) }
}

impl HostValidatedModuleExtensionRepositoriesKey {
    pub fn new(workspace: NormalizedAbsolutePath) -> Self {
        Self::new_with_scope(workspace, HostModuleExtensionUsageScope::AllSelected)
    }

    pub fn new_with_scope(
        workspace: NormalizedAbsolutePath,
        scope: HostModuleExtensionUsageScope,
    ) -> Self {
        Self { workspace, scope }
    }
}

impl fmt::Display for HostValidatedModuleExtensionRepositoriesKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "host-validated-module-extension-repositories:{}{}",
            self.workspace, self.scope
        )
    }
}

#[doc(hidden)]
pub type HostValidatedGeneratedRepositorySpecsOutcome = SourcePreparationOutcome<
    Arc<Result<HostValidatedGeneratedRepositorySpecs, HostValidatedGeneratedRepositorySpecsError>>,
>;

type ValidatedRepositoriesResult =
    Arc<Result<HostValidatedGeneratedRepositorySpecs, HostValidatedGeneratedRepositorySpecsError>>;

#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub struct ObservedHostValidatedGeneratedRepositorySpecs {
    result: ValidatedRepositoriesResult,
    observations: PathObservationEpoch,
}

#[allow(dead_code)]
impl ObservedHostValidatedGeneratedRepositorySpecs {
    pub fn result(
        &self,
    ) -> &Arc<
        Result<HostValidatedGeneratedRepositorySpecs, HostValidatedGeneratedRepositorySpecsError>,
    > {
        &self.result
    }

    pub fn observations(&self) -> &PathObservationEpoch {
        &self.observations
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
enum ValidatedModuleExtensionRepositoriesObservationError {
    Instantiation(HostInstantiatedModuleExtensionRepositoriesObservationError),
}

#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub struct HostValidatedModuleExtensionRepositoriesObservationError(
    ValidatedModuleExtensionRepositoriesObservationError,
);

#[derive(Clone, Copy)]
enum ValidatedRepositoriesMode {
    Legacy,
    Observed,
}

type ValidatedRepositoriesDriverOutcome = SourcePreparationOutcome<
    Result<
        (ValidatedRepositoriesResult, PathObservationEpoch),
        ValidatedModuleExtensionRepositoriesObservationError,
    >,
>;

fn complete_driver(
    value: Result<
        HostValidatedGeneratedRepositorySpecs,
        HostValidatedGeneratedRepositorySpecsError,
    >,
    observations: PathObservationEpoch,
) -> ValidatedRepositoriesDriverOutcome {
    SourcePreparationOutcome::Complete(Ok((Arc::new(value), observations)))
}

#[rustfmt::skip]
async fn compute_validated_repositories(ctx: &mut DiceComputations<'_>, key: &HostValidatedModuleExtensionRepositoriesKey, mode: ValidatedRepositoriesMode) -> ValidatedRepositoriesDriverOutcome {
    let child = match mode {
        ValidatedRepositoriesMode::Legacy => match ctx.compute(&HostInstantiatedModuleExtensionRepositoriesKey::new_with_scope(key.workspace.clone(), key.scope)).await {
            Ok(SourcePreparationOutcome::Need(need)) => return SourcePreparationOutcome::Need(need),
            Ok(SourcePreparationOutcome::Complete(value)) => (value, PathObservationEpoch::empty()),
            Err(error) => return complete_driver(Err(HostValidatedGeneratedRepositorySpecsError { inner: PrivateValidationError::InstantiationCompute(error.to_string().into()) }), PathObservationEpoch::empty()),
        },
        ValidatedRepositoriesMode::Observed => match ctx.compute(&HostInstantiatedModuleExtensionRepositoriesObservationKey::new_with_scope(key.workspace.clone(), key.scope)).await {
            Ok(SourcePreparationOutcome::Need(need)) => return SourcePreparationOutcome::Need(need),
            Ok(SourcePreparationOutcome::Complete(Err(error))) => return SourcePreparationOutcome::Complete(Err(ValidatedModuleExtensionRepositoriesObservationError::Instantiation(error))),
            Ok(SourcePreparationOutcome::Complete(Ok(observed))) => (observed.result().dupe(), observed.observations().dupe()),
            Err(error) => return complete_driver(Err(HostValidatedGeneratedRepositorySpecsError { inner: PrivateValidationError::InstantiationCompute(error.to_string().into()) }), PathObservationEpoch::empty()),
        },
    };
    let (result, observations) = child;
    let predecessor = match result.as_ref() {
        Ok(value) => Arc::new(value.clone()),
        Err(error) => return complete_driver(Err(HostValidatedGeneratedRepositorySpecsError { inner: PrivateValidationError::Instantiation(error.clone()) }), observations),
    };
    complete_driver(validate_repositories(predecessor).map_err(|inner| HostValidatedGeneratedRepositorySpecsError { inner }), observations)
}

#[async_trait]
impl Key for HostValidatedModuleExtensionRepositoriesKey {
    type Value = HostValidatedGeneratedRepositorySpecsOutcome;

    async fn compute(&self, ctx: &mut DiceComputations, _: &CancellationContext) -> Self::Value {
        match compute_validated_repositories(ctx, self, ValidatedRepositoriesMode::Legacy).await {
            SourcePreparationOutcome::Need(need) => SourcePreparationOutcome::Need(need),
            SourcePreparationOutcome::Complete(Ok((result, observations))) => {
                debug_assert!(observations.observations().is_empty());
                SourcePreparationOutcome::Complete(result)
            }
            SourcePreparationOutcome::Complete(Err(_)) => {
                unreachable!("legacy validation has no observed outer")
            }
        }
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x.complete_eq(y)
    }

    fn validity(value: &Self::Value) -> bool {
        value.is_complete()
    }
}

#[async_trait]
impl Key for HostValidatedModuleExtensionRepositoriesObservationKey {
    type Value = SourcePreparationOutcome<
        Result<
            ObservedHostValidatedGeneratedRepositorySpecs,
            HostValidatedModuleExtensionRepositoriesObservationError,
        >,
    >;

    async fn compute(&self, ctx: &mut DiceComputations, _: &CancellationContext) -> Self::Value {
        match compute_validated_repositories(ctx, &self.0, ValidatedRepositoriesMode::Observed)
            .await
        {
            SourcePreparationOutcome::Need(need) => SourcePreparationOutcome::Need(need),
            SourcePreparationOutcome::Complete(Err(error)) => {
                SourcePreparationOutcome::Complete(Err(
                    HostValidatedModuleExtensionRepositoriesObservationError(error),
                ))
            }
            SourcePreparationOutcome::Complete(Ok((result, observations))) => {
                SourcePreparationOutcome::Complete(Ok(
                    ObservedHostValidatedGeneratedRepositorySpecs {
                        result,
                        observations,
                    },
                ))
            }
        }
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x.complete_eq(y)
    }

    fn validity(value: &Self::Value) -> bool {
        value.is_complete()
    }
}

fn validate_repositories(
    predecessor: Arc<HostInstantiatedModuleExtensionRepositories>,
) -> Result<HostValidatedGeneratedRepositorySpecs, PrivateValidationError> {
    let (invocations, extensions) = predecessor.parts();
    if invocations.invoked.len() != extensions.len() {
        return Err(PrivateValidationError::Join {
            predecessor,
            message: "invoked and instantiated extension counts differ".into(),
        });
    }

    for (validated, (receipt, current)) in invocations
        .invoked
        .iter()
        .zip(extensions.iter())
        .enumerate()
    {
        if let Err(error) = validate_request(receipt, current) {
            match error {
                HostValidateModuleExtensionRequestError::Join(message) => {
                    return Err(PrivateValidationError::Join {
                        predecessor: predecessor.clone(),
                        message,
                    });
                }
                HostValidateModuleExtensionRequestError::Validation { offender, error } => {
                    return Err(validation_error(
                        predecessor.clone(),
                        validated,
                        current,
                        offender,
                        error,
                    ));
                }
            }
        }
    }

    Ok(HostValidatedGeneratedRepositorySpecs { predecessor })
}

pub(crate) fn validate_request(
    receipt: &crate::module_extension::HostPureModuleExtensionInvocationReceipt,
    current: &HostInstantiatedModuleExtensionRepositoriesForRequest,
) -> Result<(), HostValidateModuleExtensionRequestError> {
    let (request, repositories) = current.parts();
    if receipt.request != *request {
        return Err(HostValidateModuleExtensionRequestError::Join(
            "invoked and instantiated extension requests differ".into(),
        ));
    }
    validate_metadata(receipt, repositories)?;
    validate_parts(request.validation_parts(), repositories)
}

fn validate_metadata(
    receipt: &crate::module_extension::HostPureModuleExtensionInvocationReceipt,
    repositories: &[HostInstantiatedModuleExtensionRepository],
) -> Result<(), HostValidateModuleExtensionRequestError> {
    let generated = repositories
        .iter()
        .map(|repository| CompactString::from(repository.generated_name()))
        .collect::<SmallSet<_>>();
    validate_metadata_parts(&receipt.metadata, receipt.root_usage, &generated)
}

fn validate_metadata_parts(
    metadata: &slug_bzlmod_v2::ModuleExtensionMetadata,
    root_usage: Option<slug_bzlmod_v2::RootModuleExtensionUsage>,
    generated: &SmallSet<CompactString>,
) -> Result<(), HostValidateModuleExtensionRequestError> {
    let Some(root_usage) = root_usage else {
        return Ok(());
    };
    let resolve = |name: &str,
                   selection: &ModuleExtensionRepositorySelection|
     -> Result<SmallSet<CompactString>, HostValidateModuleExtensionRequestError> {
        match selection {
            ModuleExtensionRepositorySelection::Unspecified => Ok(SmallSet::new()),
            ModuleExtensionRepositorySelection::All => Ok(generated.clone()),
            ModuleExtensionRepositorySelection::Explicit(values) => {
                for value in values {
                    if !generated.contains(value) {
                        return Err(HostValidateModuleExtensionRequestError::Join(
                            format!(
                                "{name} contained repository '{value}' which was not generated by the extension"
                            )
                            .into(),
                        ));
                    }
                }
                Ok(values.clone())
            }
        }
    };
    let dev = resolve(
        "root_module_direct_dev_deps",
        metadata.root_module_direct_dev_deps(),
    )?;
    let regular = resolve(
        "root_module_direct_deps",
        metadata.root_module_direct_deps(),
    )?;
    if !regular.is_empty() && !root_usage.has_non_dev_dependency() {
        return Err(HostValidateModuleExtensionRequestError::Join(
            "root_module_direct_deps must be empty when the root module has no non-dev usage"
                .into(),
        ));
    }
    if !dev.is_empty() && !root_usage.has_dev_dependency() {
        return Err(HostValidateModuleExtensionRequestError::Join(
            "root_module_direct_dev_deps must be empty when the root module has no dev usage"
                .into(),
        ));
    }
    Ok(())
}

fn validate_innate_request(
    pure: &HostPureInnateRepositoryOwnerResult,
    current: &HostInstantiatedInnateRepositoryOwner,
) -> Result<(), HostValidateModuleExtensionRequestError> {
    let (inputs, repositories) = current.parts();
    if pure.inputs != *inputs {
        return Err(HostValidateModuleExtensionRequestError::Join(
            "innate invocation and instantiation inputs differ".into(),
        ));
    }
    validate_parts(inputs.validation_parts(), repositories)
}

fn validate_parts(
    (imports, overrides): (
        &[HostSelectedExtensionDefinitionImport],
        &[HostSelectedExtensionDefinitionOverride],
    ),
    repositories: &[HostInstantiatedModuleExtensionRepository],
) -> Result<(), HostValidateModuleExtensionRequestError> {
    let generated = repositories
        .iter()
        .map(|repository| CompactString::from(repository.generated_name()))
        .collect::<SmallSet<_>>();
    for import in imports {
        let (_, exported, _) = import.parts();
        if !generated.contains(exported)
            && !overrides.iter().any(|value| value.parts().0 == exported)
        {
            return Err(HostValidateModuleExtensionRequestError::Validation {
                offender: HostModuleExtensionValidationOffender::Import(import.clone()),
                error: HostModuleExtensionValidationError::MissingImport,
            });
        }
    }
    for value in overrides {
        let (name, _, must_exist) = value.parts();
        let exists = generated.contains(name);
        let error = if must_exist && !exists {
            Some(HostModuleExtensionValidationError::MissingOverride)
        } else if !must_exist && exists {
            Some(HostModuleExtensionValidationError::InjectCollision)
        } else {
            None
        };
        if let Some(error) = error {
            return Err(HostValidateModuleExtensionRequestError::Validation {
                offender: HostModuleExtensionValidationOffender::Override(value.clone()),
                error,
            });
        }
    }
    Ok(())
}

fn validation_error(
    predecessor: Arc<HostInstantiatedModuleExtensionRepositories>,
    validated: usize,
    current: &HostInstantiatedModuleExtensionRepositoriesForRequest,
    offender: HostModuleExtensionValidationOffender,
    error: HostModuleExtensionValidationError,
) -> PrivateValidationError {
    PrivateValidationError::Validation {
        predecessor,
        validated,
        current: current.clone(),
        offender,
        error,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::Hash;
    use std::hash::Hasher;
    use std::sync::Arc;
    use std::sync::Mutex;

    use dice::ActivationData;
    use dice::ActivationKind;
    use dice::ActivationTracker;
    use dice::DetectCycles;
    use dice::Dice;
    use dice::DynKey;
    use dice::Key;
    use dice::RichActivation;
    use dice::UserComputationData;
    use slug_bzlmod_v2::OverrideAttributeValue;
    use slug_bzlmod_v2::RegistryFileKey;
    use slug_bzlmod_v2::RepositoryMaterializationKey;
    use slug_bzlmod_v2::SourcePreparationOutcome;
    use slug_events_v2::EvaluationEvent;
    use slug_events_v2::EventBatch;
    use slug_workspace_v2::NormalizedAbsolutePath;
    use slug_workspace_v2::PathObservationEpoch;
    use slug_workspace_v2::PathObservationEpochKey;

    use super::*;
    use crate::bzl_module::LoadingEventBatch;
    use crate::module_extension_repository_instantiation::HostInstantiatedModuleExtensionRepositoriesObservationError;
    use crate::module_extension_repository_instantiation::HostInstantiatedModuleExtensionRepositoriesObservationKey;
    use crate::module_extension_repository_instantiation::ObservedHostInstantiatedModuleExtensionRepositories;
    use crate::module_extension_repository_instantiation::tests::WORKSPACE;
    use crate::module_extension_repository_instantiation::tests::transaction_untracked;
    use crate::module_extension_repository_instantiation::tests::transaction_with_tracker;
    const EXTENSION: &str = r#"
repo=repository_rule(lambda ctx: None)
def impl(ctx):
    repo(name='first')
    repo(name='second')
ext=module_extension(implementation=impl)
"#;

    #[test]
    #[rustfmt::skip]
    fn instantiation_observation_surface_is_validation_sibling_usable() {
        let key = HostInstantiatedModuleExtensionRepositoriesObservationKey::new(NormalizedAbsolutePath::new("/workspace").unwrap());
        assert_eq!(key.to_string(), "observed-host-instantiated-module-extension-repositories:\"/workspace\"");

        fn inspect(_value: &<HostInstantiatedModuleExtensionRepositoriesObservationKey as Key>::Value, observed: &ObservedHostInstantiatedModuleExtensionRepositories, _error: &HostInstantiatedModuleExtensionRepositoriesObservationError) {
            let _: &Arc<Result<HostInstantiatedModuleExtensionRepositories, HostInstantiatedModuleExtensionRepositoriesError>> = observed.result();
            let _: &PathObservationEpoch = observed.observations();
        }

        let _ = inspect as fn(&SourcePreparationOutcome<Result<ObservedHostInstantiatedModuleExtensionRepositories, HostInstantiatedModuleExtensionRepositoriesObservationError>>, &ObservedHostInstantiatedModuleExtensionRepositories, &HostInstantiatedModuleExtensionRepositoriesObservationError);
    }

    #[test]
    fn metadata_validation_is_root_presence_conditioned_and_checks_generated_names() {
        let generated = SmallSet::from_iter([CompactString::from("generated")]);
        let metadata = slug_bzlmod_v2::ModuleExtensionMetadata::new(
            ModuleExtensionRepositorySelection::explicit(["missing".into()]),
            ModuleExtensionRepositorySelection::explicit([]),
            false,
            slug_bzlmod_v2::Facts::default(),
        );
        assert!(validate_metadata_parts(&metadata, None, &generated).is_ok());
        assert!(matches!(
            validate_metadata_parts(
                &metadata,
                Some(slug_bzlmod_v2::RootModuleExtensionUsage::new(true, false)),
                &generated,
            ),
            Err(HostValidateModuleExtensionRequestError::Join(message))
                if message.contains("was not generated")
        ));

        let all_regular = slug_bzlmod_v2::ModuleExtensionMetadata::new(
            ModuleExtensionRepositorySelection::All,
            ModuleExtensionRepositorySelection::explicit([]),
            false,
            slug_bzlmod_v2::Facts::default(),
        );
        assert!(matches!(
            validate_metadata_parts(
                &all_regular,
                Some(slug_bzlmod_v2::RootModuleExtensionUsage::new(false, true)),
                &generated,
            ),
            Err(HostValidateModuleExtensionRequestError::Join(message))
                if message.contains("no non-dev usage")
        ));
        assert!(
            validate_metadata_parts(
                &all_regular,
                Some(slug_bzlmod_v2::RootModuleExtensionUsage::new(true, false)),
                &generated,
            )
            .is_ok()
        );

        let both_missing = slug_bzlmod_v2::ModuleExtensionMetadata::new(
            ModuleExtensionRepositorySelection::explicit(["missing_regular".into()]),
            ModuleExtensionRepositorySelection::explicit(["missing_dev".into()]),
            false,
            slug_bzlmod_v2::Facts::default(),
        );
        assert!(matches!(
            validate_metadata_parts(
                &both_missing,
                Some(slug_bzlmod_v2::RootModuleExtensionUsage::new(true, true)),
                &generated,
            ),
            Err(HostValidateModuleExtensionRequestError::Join(message))
                if message.contains("root_module_direct_dev_deps")
                    && message.contains("missing_dev")
        ));
    }
    #[derive(Default)]
    struct ValidationTracker {
        validation: Mutex<Vec<(ActivationKind, bool)>>,
        forbidden: Mutex<Vec<&'static str>>,
        activations: Mutex<Vec<(String, ActivationKind, Option<EventBatch>)>>,
        dependencies: Mutex<Vec<(String, Vec<String>)>>,
    }

    impl ActivationTracker for ValidationTracker {
        fn key_activated(
            &self,
            key: &DynKey,
            dependencies: &mut dyn Iterator<Item = &DynKey>,
            _: ActivationData,
        ) {
            self.dependencies.lock().unwrap().push((
                key.to_string(),
                dependencies.map(ToString::to_string).collect(),
            ));
        }

        fn tracks_rich_activations(&self) -> bool {
            true
        }

        fn key_activated_rich(&self, key: &DynKey, activation: RichActivation<'_>) {
            let batch = activation
                .evaluation_data()
                .and_then(LoadingEventBatch::batch_from_evaluation_data)
                .map(Dupe::dupe);
            self.activations.lock().unwrap().push((
                key.to_string(),
                activation.kind(),
                batch.clone(),
            ));
            if key
                .downcast_ref::<HostValidatedModuleExtensionRepositoriesKey>()
                .is_some()
            {
                self.validation
                    .lock()
                    .unwrap()
                    .push((activation.kind(), batch.is_some()));
            } else if key.downcast_ref::<RegistryFileKey>().is_some() {
                self.forbidden.lock().unwrap().push("registry");
            } else if key.downcast_ref::<RepositoryMaterializationKey>().is_some() {
                self.forbidden.lock().unwrap().push("materialization");
            }
        }
    }

    async fn compute(
        dice: &Arc<Dice>,
        module: &str,
    ) -> HostValidatedGeneratedRepositorySpecsOutcome {
        transaction_untracked(dice, module, EXTENSION, true)
            .await
            .compute(
                &HostValidatedModuleExtensionRepositoriesKey::new_with_scope(
                    NormalizedAbsolutePath::new(WORKSPACE).unwrap(),
                    slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
                ),
            )
            .await
            .unwrap()
    }
    async fn compute_with_extension(
        dice: &Arc<Dice>,
        module: &str,
        extension: &str,
    ) -> HostValidatedGeneratedRepositorySpecsOutcome {
        transaction_untracked(dice, module, extension, true)
            .await
            .compute(
                &HostValidatedModuleExtensionRepositoriesKey::new_with_scope(
                    NormalizedAbsolutePath::new(WORKSPACE).unwrap(),
                    slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
                ),
            )
            .await
            .unwrap()
    }

    async fn compute_observed(
        dice: &Arc<Dice>,
        module: &str,
        extension: &str,
        present: bool,
        tracker: Option<Arc<ValidationTracker>>,
    ) -> <HostValidatedModuleExtensionRepositoriesObservationKey as Key>::Value {
        let mut transaction = match tracker {
            Some(tracker) => {
                transaction_with_tracker(dice, module, extension, present, tracker).await
            }
            None => transaction_untracked(dice, module, extension, present).await,
        };
        transaction
            .compute(
                &HostValidatedModuleExtensionRepositoriesObservationKey::new_with_scope(
                    NormalizedAbsolutePath::new(WORKSPACE).unwrap(),
                    slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
                ),
            )
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn extension_metadata_capture_accepts_reproducible_and_fails_nonempty_facts() {
        let dice = crate::canonical_repository_route_tests::tests::builtin_graph_dice();
        let root_module = module("use_repo(e, first='first')", "");
        let reproducible = r#"
repo=repository_rule(lambda ctx: None)
def impl(ctx):
    repo(name='first')
    return ctx.extension_metadata(reproducible=True)
ext=module_extension(implementation=impl)
"#;
        let value = compute_with_extension(&dice, &root_module, reproducible).await;
        assert!(matches!(
            value,
            SourcePreparationOutcome::Complete(ref value) if value.is_ok()
        ));

        let explicit = reproducible.replace(
            "reproducible=True",
            "root_module_direct_deps=['first'], root_module_direct_dev_deps=[], reproducible=True",
        );
        let value = compute_with_extension(&dice, &root_module, &explicit).await;
        assert!(matches!(
            value,
            SourcePreparationOutcome::Complete(ref value) if value.is_ok()
        ));
        let missing = explicit.replace("['first']", "['missing']");
        let value = compute_with_extension(&dice, &root_module, &missing).await;
        assert!(matches!(
            value,
            SourcePreparationOutcome::Complete(ref value) if value.is_err()
        ));

        let dual_invalid_module = module("use_repo(e, bad='missing_import')", "");
        let value = compute_with_extension(&dice, &dual_invalid_module, &missing).await;
        assert!(matches!(
            value,
            SourcePreparationOutcome::Complete(value)
                if matches!(
                    value.as_ref(),
                    Err(HostValidatedGeneratedRepositorySpecsError {
                        inner: PrivateValidationError::Join { message, .. },
                    }) if message.contains("root_module_direct_deps")
                )
        ));

        let nonempty_facts = reproducible.replace(
            "reproducible=True",
            "reproducible=True, facts={'digest': 'value'}",
        );
        let value = compute_with_extension(&dice, &root_module, &nonempty_facts).await;
        assert!(matches!(
            value,
            SourcePreparationOutcome::Complete(ref value) if value.is_err()
        ));
    }

    fn observed_carrier(
        value: &<HostValidatedModuleExtensionRepositoriesObservationKey as Key>::Value,
    ) -> &ObservedHostValidatedGeneratedRepositorySpecs {
        match value {
            SourcePreparationOutcome::Complete(Ok(value)) => value,
            value => panic!("expected observed validation carrier: {value:?}"),
        }
    }

    fn module(imports: &str, directive: &str) -> String {
        // This positive validation fixture uses its ordinary main-self alias.
        format!(
            "module(name='consumer')\ne=use_extension('//:ext.bzl','ext')\n{imports}\n{directive}\n"
        )
    }

    fn module_for_root(root: &str, imports: &str, directive: &str) -> String {
        format!(
            "module(name='{root}')\ne=use_extension('//:ext.bzl','ext')\n{imports}\n{directive}\n"
        )
    }
    fn external_style_view(
        value: &crate::HostValidatedGeneratedRepositorySpecs,
    ) -> Vec<(String, String)> {
        let rows = value.iter();
        assert_eq!(rows.len(), rows.size_hint().0);
        rows.map(|(name, spec, _, _)| {
            (name.as_str().to_owned(), spec.rule_id.rule_name.to_string())
        })
        .collect()
    }

    #[tokio::test]
    async fn real_validation_orders_imports_before_polarity_and_restores() {
        let dice = crate::canonical_repository_route_tests::tests::builtin_graph_dice();
        let valid = module("use_repo(e, one='first', two='second')", "");
        let a = compute(&dice, &valid).await;
        let warm = compute(&dice, &valid).await;
        assert!(HostValidatedModuleExtensionRepositoriesKey::equality(
            &a, &warm
        ));
        assert!(HostValidatedModuleExtensionRepositoriesKey::validity(&a));
        assert!(matches!(a, SourcePreparationOutcome::Complete(ref value) if value.is_ok()));
        let SourcePreparationOutcome::Complete(value) = &a else {
            panic!("validation must complete")
        };
        let rows = external_style_view(value.as_ref().as_ref().unwrap());
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|(_, rule)| rule == "repo"));
        assert!(rows[0].0.ends_with("+first"));
        assert!(rows[1].0.ends_with("+second"));

        let missing = compute(
            &dice,
            &module(
                "use_repo(e, bad='missing')",
                "override_repo(e, absent='consumer')",
            ),
        )
        .await;
        assert!(matches!(
            missing,
            SourcePreparationOutcome::Complete(value)
                if matches!(
                    value.as_ref(),
                    Err(HostValidatedGeneratedRepositorySpecsError { inner: PrivateValidationError::Validation {
                        error: HostModuleExtensionValidationError::MissingImport,
                        ..
                    } })
                )
        ));

        let override_backed = compute(
            &dice,
            &module(
                "use_repo(e, virtual_alias='virtual')",
                "override_repo(e, virtual='consumer')",
            ),
        )
        .await;
        assert!(matches!(
            override_backed,
            SourcePreparationOutcome::Complete(value)
                if matches!(
                    value.as_ref(),
                    Err(HostValidatedGeneratedRepositorySpecsError { inner: PrivateValidationError::Validation {
                        error: HostModuleExtensionValidationError::MissingOverride,
                        ..
                    } })
                )
        ));

        let missing_override =
            compute(&dice, &module("", "override_repo(e, absent='consumer')")).await;
        assert!(matches!(
            missing_override,
            SourcePreparationOutcome::Complete(value)
                if matches!(
                    value.as_ref(),
                    Err(HostValidatedGeneratedRepositorySpecsError { inner: PrivateValidationError::Validation {
                        error: HostModuleExtensionValidationError::MissingOverride,
                        ..
                    } })
                )
        ));

        let inject_collision =
            compute(&dice, &module("", "inject_repo(e, first='consumer')")).await;
        assert!(matches!(
            inject_collision,
            SourcePreparationOutcome::Complete(value)
                if matches!(
                    value.as_ref(),
                    Err(HostValidatedGeneratedRepositorySpecsError { inner: PrivateValidationError::Validation {
                        error: HostModuleExtensionValidationError::InjectCollision,
                        ..
                    } })
                )
        ));

        let restored = compute(&dice, &valid).await;
        assert!(HostValidatedModuleExtensionRepositoriesKey::equality(
            &a, &restored
        ));
    }

    #[tokio::test]
    async fn public_view_retains_overridden_rows_full_specs_and_request_order() {
        let dice = crate::canonical_repository_route_tests::tests::builtin_graph_dice();
        let module = |swap: bool, generated: &str, injected: &str, target: &str, swap_ops: bool| {
            let alpha = format!(
                "a=use_extension('//:ext.bzl','alpha')\nuse_repo(a, first_alias='first')\noverride_repo(a, {generated}='root_alias')\n{}{}",
                if swap_ops {
                    "inject_repo(a, other='root_alias')\n".to_owned()
                } else {
                    format!("inject_repo(a, {injected}='{target}')\n")
                },
                if swap_ops {
                    format!("inject_repo(a, {injected}='{target}')\n")
                } else {
                    "inject_repo(a, other='root_alias')\n".to_owned()
                },
            );
            let beta = "b=use_extension('//:ext.bzl','beta')\n";
            format!(
                "module(name='consumer', repo_name='root_alias')\n{}{}",
                if swap { beta } else { &alpha },
                if swap { &alpha } else { beta },
            )
        };
        let source = |rule: &str, attr: &str, value: &str, target: &str, target_first: bool| {
            let kwargs = if target_first {
                format!("target='{target}', {attr}='{value}'")
            } else {
                format!("{attr}='{value}', target='{target}'")
            };
            format!(
                r#"alpha_rule=repository_rule(lambda ctx: None, attrs={{'{attr}':attr.string(),'target':attr.label()}})
beta_rule=repository_rule(lambda ctx: None, attrs={{'count':attr.int(),'target':attr.label()}})
def alpha_impl(ctx):
    {rule}(name='first', {kwargs})
    {rule}(name='second', {attr}='two', target='@first//:item')
def beta_impl(ctx):
    beta_rule(name='third', count=3, target='@third//:item')
alpha=module_extension(implementation=alpha_impl)
beta=module_extension(implementation=beta_impl)
"#
            )
        };
        let baseline_module = module(false, "first", "injected", "root_alias", false);
        let baseline_source = source("alpha_rule", "text", "one", "@second//:item", false);
        let a = compute_with_extension(&dice, &baseline_module, &baseline_source).await;
        let SourcePreparationOutcome::Complete(value) = &a else {
            panic!("publication must complete")
        };
        let rows = value.as_ref().as_ref().unwrap().iter().collect::<Vec<_>>();
        assert_eq!(rows.len(), 3);
        assert!(rows[0].0.as_str().ends_with("+first"));
        assert!(rows[1].0.as_str().ends_with("+second"));
        assert!(rows[2].0.as_str().ends_with("+third"));
        assert_eq!(rows[0].2, "first");
        assert_eq!(rows[1].2, "second");
        assert_eq!(rows[2].2, "third");
        assert_eq!(rows[0].3.context_repo(), rows[0].0);
        assert_eq!(rows[1].3.context_repo(), rows[1].0);
        assert_eq!(rows[2].3.context_repo(), rows[2].0);
        assert!(std::ptr::eq(rows[0].3.entries(), rows[1].3.entries()));
        assert!(!std::ptr::eq(rows[1].3.entries(), rows[2].3.entries()));
        let first = ApparentRepoName::new("first").unwrap();
        let second = ApparentRepoName::new("second").unwrap();
        let third = ApparentRepoName::new("third").unwrap();
        let root_alias = ApparentRepoName::new("root_alias").unwrap();
        let injected = ApparentRepoName::new("injected").unwrap();
        let other = ApparentRepoName::new("other").unwrap();
        assert_eq!(
            rows[0].3.entries().get(&root_alias),
            Some(&CanonicalRepoName::root())
        );
        assert_eq!(
            rows[0].3.entries().get(&first),
            Some(&CanonicalRepoName::root())
        );
        assert_eq!(rows[0].3.entries().get(&second), Some(rows[1].0));
        assert_eq!(rows[2].3.entries().get(&third), Some(rows[2].0));
        assert_eq!(
            rows[0].3.entries().get(&injected),
            Some(&CanonicalRepoName::root())
        );
        assert_eq!(
            rows[0].3.entries().get(&other),
            Some(&CanonicalRepoName::root())
        );
        let alpha_names = rows[0]
            .3
            .entries()
            .keys()
            .filter_map(|name| {
                matches!(
                    name.as_str(),
                    "root_alias" | "first" | "second" | "injected" | "other"
                )
                .then_some(name.as_str())
            })
            .collect::<Vec<_>>();
        assert_eq!(
            alpha_names,
            ["root_alias", "first", "second", "injected", "other"]
        );
        let swapped_mapping = compute_with_extension(
            &dice,
            &module(false, "first", "injected", "root_alias", true),
            &baseline_source,
        )
        .await;
        let SourcePreparationOutcome::Complete(swapped_value) = &swapped_mapping else {
            panic!("swapped mapping must complete")
        };
        let swapped_rows = swapped_value
            .as_ref()
            .as_ref()
            .unwrap()
            .iter()
            .collect::<Vec<_>>();
        assert_eq!(
            swapped_rows[0]
                .3
                .entries()
                .keys()
                .filter_map(|name| {
                    matches!(name.as_str(), "injected" | "other").then_some(name.as_str())
                })
                .collect::<Vec<_>>(),
            ["other", "injected"]
        );
        assert!(!HostValidatedModuleExtensionRepositoriesKey::equality(
            &a,
            &swapped_mapping
        ));
        let restored_mapping =
            compute_with_extension(&dice, &baseline_module, &baseline_source).await;
        assert!(HostValidatedModuleExtensionRepositoriesKey::equality(
            &a,
            &restored_mapping
        ));
        assert_eq!(rows[0].1.rule_id.rule_name, "alpha_rule");
        assert_eq!(rows[2].1.rule_id.rule_name, "beta_rule");
        assert!(
            rows[0]
                .1
                .rule_id
                .bzl_file
                .to_string()
                .ends_with("//:ext.bzl")
        );
        assert_eq!(
            rows[0]
                .1
                .attributes
                .keys()
                .map(|name| name.as_str())
                .collect::<Vec<_>>(),
            ["text", "target"]
        );
        assert_eq!(
            rows[0].1.attributes.get("text"),
            Some(&OverrideAttributeValue::String("one".into()))
        );
        assert!(matches!(
            rows[0].1.attributes.get("target"),
            Some(OverrideAttributeValue::Label(label))
                if label.to_string().contains("+second//:item")
        ));

        let variants = [
            (
                module(false, "renamed", "injected", "root_alias", false),
                source("alpha_rule", "text", "one", "@second//:item", false)
                    .replace("name='first'", "name='renamed'"),
            ),
            (
                baseline_module.clone(),
                source("renamed_rule", "text", "one", "@second//:item", false)
                    .replace("alpha_rule=", "renamed_rule="),
            ),
            (
                baseline_module.clone(),
                source("alpha_rule", "message", "one", "@second//:item", false),
            ),
            (
                baseline_module.clone(),
                source("alpha_rule", "text", "changed", "@second//:item", false),
            ),
            (
                baseline_module.clone(),
                source("alpha_rule", "text", "one", "@second//:item", true),
            ),
            (
                baseline_module.clone(),
                source("alpha_rule", "text", "one", "@first//:item", false),
            ),
            (
                module(true, "first", "injected", "root_alias", false),
                baseline_source.clone(),
            ),
            (
                module(false, "first", "other", "root_alias", false),
                baseline_source.clone(),
            ),
            (
                module(false, "first", "injected", "first_alias", false),
                baseline_source.clone(),
            ),
        ];
        for (variant_module, variant_source) in variants {
            let changed = compute_with_extension(&dice, &variant_module, &variant_source).await;
            assert!(!HostValidatedModuleExtensionRepositoriesKey::equality(
                &a, &changed
            ));
            let restored = compute_with_extension(&dice, &baseline_module, &baseline_source).await;
            assert!(HostValidatedModuleExtensionRepositoriesKey::equality(
                &a, &restored
            ));
        }
    }
    #[tokio::test]
    async fn success_boundaries_and_structural_identity_restore() {
        let dice = crate::canonical_repository_route_tests::tests::builtin_graph_dice();

        let alias_a = compute(&dice, &module("use_repo(e, local='first')", "")).await;
        let alias_b = compute(&dice, &module("use_repo(e, renamed='first')", "")).await;
        assert!(matches!(
            alias_a,
            SourcePreparationOutcome::Complete(ref value) if value.is_ok()
        ));
        assert!(!HostValidatedModuleExtensionRepositoriesKey::equality(
            &alias_a, &alias_b
        ));
        let alias_restored = compute(&dice, &module("use_repo(e, local='first')", "")).await;
        assert!(HostValidatedModuleExtensionRepositoriesKey::equality(
            &alias_a,
            &alias_restored
        ));

        let override_present =
            compute(&dice, &module("", "override_repo(e, first='consumer')")).await;
        let inject_absent = compute(&dice, &module("", "inject_repo(e, absent='consumer')")).await;
        assert!(matches!(
            override_present,
            SourcePreparationOutcome::Complete(ref value) if value.is_ok()
        ));
        assert!(matches!(
            inject_absent,
            SourcePreparationOutcome::Complete(ref value) if value.is_ok()
        ));

        let missing_a = compute(
            &dice,
            &module("use_repo(e, a='missing_a', b='missing_b')", ""),
        )
        .await;
        let missing_b = compute(
            &dice,
            &module("use_repo(e, b='missing_b', a='missing_a')", ""),
        )
        .await;
        for (value, expected) in [(&missing_a, "a"), (&missing_b, "b")] {
            assert!(matches!(
                value,
                SourcePreparationOutcome::Complete(value)
                    if matches!(
                        value.as_ref(),
                        Err(HostValidatedGeneratedRepositorySpecsError { inner: PrivateValidationError::Validation {
                            offender: HostModuleExtensionValidationOffender::Import(import),
                            error: HostModuleExtensionValidationError::MissingImport,
                            ..
                        } }) if import.parts().0 == expected
                    )
            ));
        }
        assert!(!HostValidatedModuleExtensionRepositoriesKey::equality(
            &missing_a, &missing_b
        ));
        let missing_restored = compute(
            &dice,
            &module("use_repo(e, a='missing_a', b='missing_b')", ""),
        )
        .await;
        assert!(HostValidatedModuleExtensionRepositoriesKey::equality(
            &missing_a,
            &missing_restored
        ));

        let target_a = compute(&dice, &module("", "override_repo(e, absent='consumer')")).await;
        let target_b = compute(&dice, &module("", "override_repo(e, absent='platforms')")).await;
        assert!(!HostValidatedModuleExtensionRepositoriesKey::equality(
            &target_a, &target_b
        ));
        let target_restored =
            compute(&dice, &module("", "override_repo(e, absent='consumer')")).await;
        assert!(HostValidatedModuleExtensionRepositoriesKey::equality(
            &target_a,
            &target_restored
        ));

        let empty_extension =
            "def impl(ctx):\n    pass\next=module_extension(implementation=impl)\n";
        let empty = compute_with_extension(&dice, &module("", ""), empty_extension).await;
        assert!(matches!(
            empty,
            SourcePreparationOutcome::Complete(ref value) if value.is_ok()
        ));
        let one_call_extension = "repo=repository_rule(lambda ctx: None)\ndef impl(ctx):\n    repo(name='first')\next=module_extension(implementation=impl)\n";
        let one_call = compute_with_extension(
            &dice,
            &module("use_repo(e, local='first')", ""),
            one_call_extension,
        )
        .await;
        assert!(!HostValidatedModuleExtensionRepositoriesKey::equality(
            &alias_a, &one_call
        ));
        let calls_restored = compute(&dice, &module("use_repo(e, local='first')", "")).await;
        assert!(HostValidatedModuleExtensionRepositoriesKey::equality(
            &alias_a,
            &calls_restored
        ));
    }
    #[tokio::test]
    async fn offender_fields_locations_order_and_polarity_restore() {
        let dice = crate::canonical_repository_route_tests::tests::builtin_graph_dice();

        let import_a = compute(&dice, &module("use_repo(e, local='missing_a')", "")).await;
        let import_b = compute(&dice, &module("use_repo(e, local='missing_b')", "")).await;
        let import_location = compute(
            &dice,
            "module(name='consumer')\ne = use_extension('//:ext.bzl','ext')\nuse_repo(e, local='missing_a')\n",
        )
        .await;
        for (value, exported, column) in [
            (&import_a, "missing_a", 16),
            (&import_b, "missing_b", 16),
            (&import_location, "missing_a", 18),
        ] {
            assert!(matches!(
                value,
                SourcePreparationOutcome::Complete(value)
                    if matches!(
                        value.as_ref(),
                        Err(HostValidatedGeneratedRepositorySpecsError { inner: PrivateValidationError::Validation {
                            validated: 0,
                            offender: HostModuleExtensionValidationOffender::Import(import),
                            error: HostModuleExtensionValidationError::MissingImport,
                            ..
                        } }) if import.parts().0 == "local"
                            && import.parts().1 == exported
                            && import.parts().2.start_column == column
                    )
            ));
        }
        assert!(!HostValidatedModuleExtensionRepositoriesKey::equality(
            &import_a, &import_b
        ));
        assert!(!HostValidatedModuleExtensionRepositoriesKey::equality(
            &import_a,
            &import_location
        ));
        let import_restored = compute(&dice, &module("use_repo(e, local='missing_a')", "")).await;
        assert!(HostValidatedModuleExtensionRepositoriesKey::equality(
            &import_a,
            &import_restored
        ));

        let override_a = compute(&dice, &module("", "override_repo(e, absent='consumer')")).await;
        let override_b = compute(&dice, &module("", "override_repo(e, other='consumer')")).await;
        let order_a = compute(
            &dice,
            &module(
                "",
                "override_repo(e, other='consumer')\noverride_repo(e, absent='consumer')",
            ),
        )
        .await;
        let order_b = compute(
            &dice,
            &module(
                "",
                "override_repo(e, absent='consumer')\noverride_repo(e, other='consumer')",
            ),
        )
        .await;
        let override_location =
            compute(&dice, &module("", "\noverride_repo(e, absent='consumer')")).await;
        for (value, name, line) in [
            (&override_a, "absent", 4),
            (&override_b, "other", 4),
            (&order_a, "other", 4),
            (&order_b, "absent", 4),
            (&override_location, "absent", 5),
        ] {
            assert!(matches!(
                value,
                SourcePreparationOutcome::Complete(value)
                    if matches!(
                        value.as_ref(),
                        Err(HostValidatedGeneratedRepositorySpecsError { inner: PrivateValidationError::Validation {
                            validated: 0,
                            offender: HostModuleExtensionValidationOffender::Override(row),
                            error: HostModuleExtensionValidationError::MissingOverride,
                            ..
                        } }) if row.parts().0 == name
                            && row.parts().2
                            && row.location().start_line == line
                    )
            ));
        }
        assert!(!HostValidatedModuleExtensionRepositoriesKey::equality(
            &override_a,
            &override_b
        ));
        assert!(!HostValidatedModuleExtensionRepositoriesKey::equality(
            &order_a, &order_b
        ));
        assert!(!HostValidatedModuleExtensionRepositoriesKey::equality(
            &override_a,
            &override_location
        ));

        let polarity_a = compute(&dice, &module("", "override_repo(e, first='consumer')")).await;
        let polarity_b = compute(&dice, &module("", "inject_repo(e, first='consumer')")).await;
        assert!(matches!(
            polarity_a,
            SourcePreparationOutcome::Complete(ref value) if value.is_ok()
        ));
        assert!(matches!(
            polarity_b,
            SourcePreparationOutcome::Complete(ref value)
                if matches!(
                    value.as_ref(),
                    Err(HostValidatedGeneratedRepositorySpecsError { inner: PrivateValidationError::Validation {
                        offender: HostModuleExtensionValidationOffender::Override(row),
                        error: HostModuleExtensionValidationError::InjectCollision,
                        ..
                    } }) if row.parts().0 == "first" && !row.parts().2
                )
        ));
        assert!(!HostValidatedModuleExtensionRepositoriesKey::equality(
            &polarity_a,
            &polarity_b
        ));
        let polarity_restored =
            compute(&dice, &module("", "override_repo(e, first='consumer')")).await;
        assert!(HostValidatedModuleExtensionRepositoriesKey::equality(
            &polarity_a,
            &polarity_restored
        ));
        let override_restored =
            compute(&dice, &module("", "override_repo(e, absent='consumer')")).await;
        assert!(HostValidatedModuleExtensionRepositoriesKey::equality(
            &override_a,
            &override_restored
        ));
        let order_restored = compute(
            &dice,
            &module(
                "",
                "override_repo(e, other='consumer')\noverride_repo(e, absent='consumer')",
            ),
        )
        .await;
        assert!(HostValidatedModuleExtensionRepositoriesKey::equality(
            &order_a,
            &order_restored
        ));
    }
    #[tokio::test]
    async fn real_validation_reuses_without_events_and_retains_prefix_context() {
        let dice = crate::canonical_repository_route_tests::tests::builtin_graph_dice();
        let tracker = Arc::new(ValidationTracker::default());
        let extension = r#"
repo=repository_rule(lambda ctx: None)
def impl(ctx):
    repo(name='generated')
first=module_extension(implementation=impl)
second=module_extension(implementation=impl)
"#;
        let module = "module(name='consumer')\na=use_extension('//:ext.bzl','first')\nuse_repo(a, ok='generated')\nb=use_extension('//:ext.bzl','second')\nuse_repo(b, bad='missing')\n";
        // Source discovery and the real builtin environment are an explicit
        // prerequisite. The tracker below guards invocation/instantiation/
        // validation from speculative registry or materialization work.
        let mut source_transaction = transaction_untracked(&dice, module, extension, true).await;
        let prepared_key = crate::bzl_module::HostPreparedModuleExtensionInputsKey::new_with_scope(
            NormalizedAbsolutePath::new(WORKSPACE).unwrap(),
            slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
        );
        let prepared = source_transaction.compute(&prepared_key).await.unwrap();
        assert!(matches!(prepared, SourcePreparationOutcome::Complete(value) if value.is_ok()));
        let mut user_data = UserComputationData {
            cycle_detector: Some(crate::cycle_detector::bzl_load_cycle_detector()),
            activation_tracker: Some(tracker.clone()),
            ..Default::default()
        };
        user_data.data.set(slug_events_v2::CaptureEvaluationEvents);
        let mut transaction = source_transaction
            .into_updater()
            .commit_with_data(user_data)
            .await;
        let key = HostValidatedModuleExtensionRepositoriesKey::new_with_scope(
            NormalizedAbsolutePath::new(WORKSPACE).unwrap(),
            slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
        );
        let error = transaction.compute(&key).await.unwrap();
        let SourcePreparationOutcome::Complete(value) = &error else {
            panic!("validation must complete")
        };
        assert!(matches!(
            value.as_ref(),
            Err(HostValidatedGeneratedRepositorySpecsError { inner: PrivateValidationError::Validation {
                validated: 1,
                offender: HostModuleExtensionValidationOffender::Import(import),
                error: HostModuleExtensionValidationError::MissingImport,
                ..
            } }) if import.parts().0 == "bad" && import.parts().1 == "missing"
        ));
        let reused = transaction.compute(&key).await.unwrap();
        assert!(HostValidatedModuleExtensionRepositoriesKey::equality(
            &error, &reused
        ));
        assert_eq!(
            *tracker.validation.lock().unwrap(),
            [
                (ActivationKind::Evaluated, false),
                (ActivationKind::Reused, false),
            ]
        );
        assert!(tracker.forbidden.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn corrupted_count_and_full_request_joins_fail_closed() {
        let dice = crate::canonical_repository_route_tests::tests::builtin_graph_dice();
        let extension = r#"
repo=repository_rule(lambda ctx: None)
def impl(ctx):
    repo(name='generated')
first=module_extension(implementation=impl)
second=module_extension(implementation=impl)
"#;
        let module = "module(name='consumer')\na=use_extension('//:ext.bzl','first')\nuse_repo(a, one='generated')\nb=use_extension('//:ext.bzl','second')\nuse_repo(b, two='generated')\n";
        let mut transaction = transaction_untracked(&dice, module, extension, true).await;
        let value = transaction
            .compute(
                &HostValidatedModuleExtensionRepositoriesKey::new_with_scope(
                    NormalizedAbsolutePath::new(WORKSPACE).unwrap(),
                    slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
                ),
            )
            .await
            .unwrap();
        let SourcePreparationOutcome::Complete(value) = value else {
            panic!("validation must complete")
        };
        let predecessor = value.as_ref().as_ref().unwrap().predecessor.clone();

        let count =
            validate_repositories(Arc::new(predecessor.with_truncated_extensions_for_test()));
        assert!(matches!(
            count,
            Err(PrivateValidationError::Join { ref message, .. })
                if message.contains("counts differ")
        ));

        let request = validate_repositories(Arc::new(predecessor.with_swapped_requests_for_test()));
        assert!(matches!(
            request,
            Err(PrivateValidationError::Join { ref message, .. })
                if message.contains("requests differ")
        ));
    }
    #[tokio::test]
    async fn predecessor_need_is_invalid_and_self_unequal() {
        let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
        let _initial = transaction_untracked(
            &dice,
            "module(name='bazel_tools')\ne=use_extension('//:ext.bzl','ext')\n",
            EXTENSION,
            true,
        )
        .await;
        let mut updater = dice.updater_with_data(UserComputationData {
            cycle_detector: Some(crate::cycle_detector::bzl_load_cycle_detector()),
            ..Default::default()
        });
        updater
            .changed_to(vec![(
                PathObservationEpochKey,
                PathObservationEpoch::new([]).unwrap(),
            )])
            .unwrap();
        let mut transaction = updater.commit().await;
        let value = transaction
            .compute(
                &HostValidatedModuleExtensionRepositoriesKey::new_with_scope(
                    NormalizedAbsolutePath::new(WORKSPACE).unwrap(),
                    slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
                ),
            )
            .await
            .unwrap();
        assert!(!HostValidatedModuleExtensionRepositoriesKey::validity(
            &value
        ));
        assert!(!HostValidatedModuleExtensionRepositoriesKey::equality(
            &value, &value
        ));
        assert!(matches!(value, SourcePreparationOutcome::Need(_)));
    }

    #[tokio::test]
    async fn predecessor_error_is_terminal() {
        let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
        let mut transaction = transaction_untracked(
            &dice,
            "module(name='bazel_tools')\ne=use_extension('//:ext.bzl','ext')\n",
            EXTENSION,
            false,
        )
        .await;
        let value = transaction
            .compute(
                &HostValidatedModuleExtensionRepositoriesKey::new_with_scope(
                    NormalizedAbsolutePath::new(WORKSPACE).unwrap(),
                    slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
                ),
            )
            .await
            .unwrap();
        assert!(HostValidatedModuleExtensionRepositoriesKey::validity(
            &value
        ));
        assert!(matches!(
            value,
            SourcePreparationOutcome::Complete(result)
                if matches!(
                    result.as_ref(),
                    Err(HostValidatedGeneratedRepositorySpecsError { inner: PrivateValidationError::Instantiation(_) })
                )
        ));
    }

    #[tokio::test]
    async fn observed_validation_identity_finisher_and_terminal_algebra() {
        let workspace = NormalizedAbsolutePath::new(WORKSPACE).unwrap();
        let key = HostValidatedModuleExtensionRepositoriesObservationKey::new_with_scope(
            workspace.clone(),
            slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
        );
        let same = HostValidatedModuleExtensionRepositoriesObservationKey::new_with_scope(
            workspace.clone(),
            slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
        );
        let other = HostValidatedModuleExtensionRepositoriesObservationKey::new_with_scope(
            NormalizedAbsolutePath::new("/other").unwrap(),
            slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
        );
        let hash = |key: &HostValidatedModuleExtensionRepositoriesObservationKey| {
            let mut hasher = DefaultHasher::new();
            key.hash(&mut hasher);
            hasher.finish()
        };
        assert_eq!(
            key.to_string(),
            "observed-host-validated-module-extension-repositories:\"/module-extension-repository-instantiation\":root-usages"
        );
        assert_eq!(key, same);
        assert_ne!(key, other);
        assert_eq!(hash(&key), hash(&same));
        assert_ne!(hash(&key), hash(&other));

        let dice = crate::canonical_repository_route_tests::tests::builtin_graph_dice();
        let success_module = module("use_repo(e, one='first', two='second')", "");
        let success = compute_observed(&dice, &success_module, EXTENSION, true, None).await;
        let carrier = observed_carrier(&success);
        assert!(carrier.result().is_ok());
        assert!(!carrier.observations().observations().is_empty());
        assert!(HostValidatedModuleExtensionRepositoriesObservationKey::validity(&success));
        assert!(
            HostValidatedModuleExtensionRepositoriesObservationKey::equality(&success, &success)
        );

        for (module, extension, present) in [
            (success_module.clone(), EXTENSION, true),
            (module("use_repo(e, bad='missing')", ""), EXTENSION, true),
            (
                module("", "override_repo(e, absent='consumer')"),
                EXTENSION,
                true,
            ),
            (
                module("", "inject_repo(e, first='consumer')"),
                EXTENSION,
                true,
            ),
            (success_module.clone(), EXTENSION, false),
        ] {
            let case_dice = crate::canonical_repository_route_tests::tests::builtin_graph_dice();
            let mut legacy_tx =
                transaction_untracked(&case_dice, &module, extension, present).await;
            let legacy = legacy_tx
                .compute(
                    &HostValidatedModuleExtensionRepositoriesKey::new_with_scope(
                        workspace.clone(),
                        slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
                    ),
                )
                .await
                .unwrap();
            let observed = compute_observed(&case_dice, &module, extension, present, None).await;
            let SourcePreparationOutcome::Complete(legacy) = legacy else {
                panic!("legacy validation must complete")
            };
            assert_eq!(
                legacy.as_ref(),
                observed_carrier(&observed).result().as_ref()
            );
        }
        assert!(matches!(
            observed_carrier(
                &compute_observed(
                    &dice,
                    &module("use_repo(e, bad='missing')", ""),
                    EXTENSION,
                    true,
                    None,
                )
                .await
            )
            .result()
            .as_ref(),
            Err(HostValidatedGeneratedRepositorySpecsError {
                inner: PrivateValidationError::Validation {
                    validated: 0,
                    offender: HostModuleExtensionValidationOffender::Import(_),
                    error: HostModuleExtensionValidationError::MissingImport,
                    ..
                }
            })
        ));

        let join_module = "module(name='consumer')\na=use_extension('//:ext.bzl','first')\nb=use_extension('//:ext.bzl','second')\n";
        let join_source = r#"repo=repository_rule(lambda ctx: None)
def impl(ctx):
    repo(name='generated')
first=module_extension(implementation=impl)
second=module_extension(implementation=impl)
"#;
        let join = compute_observed(&dice, join_module, join_source, true, None).await;
        let predecessor = observed_carrier(&join)
            .result()
            .as_ref()
            .as_ref()
            .unwrap()
            .predecessor
            .clone();
        assert!(matches!(
            validate_repositories(Arc::new(predecessor.with_truncated_extensions_for_test())),
            Err(PrivateValidationError::Join { predecessor, ref message })
                if predecessor.parts().0.invoked.len() == 2 && message.contains("counts differ")
        ));
        assert!(matches!(
            validate_repositories(Arc::new(predecessor.with_swapped_requests_for_test())),
            Err(PrivateValidationError::Join { predecessor, ref message })
                if predecessor.parts().0.invoked.len() == 2 && message.contains("requests differ")
        ));

        let tracker = Arc::new(ValidationTracker::default());
        let need_module = "module(name='consumer')\nbazel_dep(name='dep',version='1.0')\nlocal_path_override(module_name='dep',path='dep')\ne=use_extension('//:ext.bzl','ext')\n";
        let need = compute_observed(
            &crate::canonical_repository_route_tests::tests::builtin_graph_dice(),
            need_module,
            EXTENSION,
            true,
            Some(tracker.clone()),
        )
        .await;
        assert!(matches!(need, SourcePreparationOutcome::Need(_)));
        assert!(!HostValidatedModuleExtensionRepositoriesObservationKey::validity(&need));
        assert!(!HostValidatedModuleExtensionRepositoriesObservationKey::equality(&need, &need));
        assert_eq!(
            tracker
                .dependencies
                .lock()
                .unwrap()
                .iter()
                .find(|(name, _)| name == &key.to_string())
                .unwrap()
                .1,
            [
                HostInstantiatedModuleExtensionRepositoriesObservationKey::new_with_scope(
                    workspace,
                    slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages
                )
                .to_string()
            ]
        );
        assert!(
            tracker
                .activations
                .lock()
                .unwrap()
                .iter()
                .filter(|(name, _, _)| name == &key.to_string())
                .all(|(_, _, batch)| batch.is_none())
        );

        let source = include_str!("module_extension_repository_validation.rs");
        let producer = &source[source.find("type ValidatedRepositoriesResult").unwrap()
            ..source.find("fn validate_repositories(").unwrap()];
        assert_eq!(
            producer
                .matches("HostInstantiatedModuleExtensionRepositoriesObservationKey::new")
                .count(),
            1
        );
        assert!(producer.contains(
            "ValidatedModuleExtensionRepositoriesObservationError::Instantiation(error)"
        ));
        assert!(!producer.contains("union_"));
        assert!(!producer.contains("store_evaluation_data"));
    }

    #[tokio::test]
    async fn observed_validation_real_order_events_and_parity() {
        let extension = r#"print('load')
repo=repository_rule(lambda ctx: None)
def first_impl(ctx):
    print('invoke-first')
    repo(name='generated')
def second_impl(ctx):
    print('invoke-second')
    repo(name='generated')
first=module_extension(implementation=first_impl)
second=module_extension(implementation=second_impl)
"#;
        let module = "module(name='consumer')\na=use_extension('//:ext.bzl','first')\nuse_repo(a, ok='generated')\nb=use_extension('//:ext.bzl','second')\nuse_repo(b, bad='missing')\noverride_repo(b, absent='consumer')\n";
        let dice = crate::canonical_repository_route_tests::tests::builtin_graph_dice();
        let tracker = Arc::new(ValidationTracker::default());
        let observed =
            compute_observed(&dice, module, extension, true, Some(tracker.clone())).await;
        let validation_carrier = observed_carrier(&observed);
        assert!(matches!(
            validation_carrier.result().as_ref(),
            Err(HostValidatedGeneratedRepositorySpecsError {
                inner: PrivateValidationError::Validation {
                    predecessor,
                    validated: 1,
                    current,
                    offender: HostModuleExtensionValidationOffender::Import(import),
                    error: HostModuleExtensionValidationError::MissingImport,
                }
            }) if predecessor.parts().0.invoked.len() == 2
                && current.parts().0 == &predecessor.parts().0.invoked[1].request
                && import.parts().0 == "bad"
                && import.parts().1 == "missing"
        ));

        let mut legacy_tx =
            transaction_with_tracker(&dice, module, extension, true, tracker.clone()).await;
        let legacy_key = HostValidatedModuleExtensionRepositoriesKey::new_with_scope(
            NormalizedAbsolutePath::new(WORKSPACE).unwrap(),
            slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
        );
        let legacy = legacy_tx.compute(&legacy_key).await.unwrap();
        let SourcePreparationOutcome::Complete(legacy) = legacy else {
            panic!("legacy validation must complete")
        };
        assert_eq!(legacy.as_ref(), validation_carrier.result().as_ref());

        let observed_key = HostValidatedModuleExtensionRepositoriesObservationKey::new_with_scope(
            NormalizedAbsolutePath::new(WORKSPACE).unwrap(),
            slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
        );
        let dependencies = tracker.dependencies.lock().unwrap();
        assert_eq!(
            dependencies
                .iter()
                .find(|(name, _)| name == &observed_key.to_string())
                .unwrap()
                .1,
            [
                HostInstantiatedModuleExtensionRepositoriesObservationKey::new_with_scope(
                    NormalizedAbsolutePath::new(WORKSPACE).unwrap(),
                    slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages
                )
                .to_string()
            ]
        );
        assert_eq!(
            dependencies
                .iter()
                .find(|(name, _)| name == &legacy_key.to_string())
                .unwrap()
                .1,
            [
                HostInstantiatedModuleExtensionRepositoriesKey::new_with_scope(
                    NormalizedAbsolutePath::new(WORKSPACE).unwrap(),
                    slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages
                )
                .to_string()
            ]
        );
        drop(dependencies);
        let activations = tracker.activations.lock().unwrap();
        let parent_rows = activations
            .iter()
            .filter(|(name, _, _)| name == &observed_key.to_string())
            .collect::<Vec<_>>();
        assert_eq!(parent_rows.len(), 1);
        assert_eq!(parent_rows[0].1, ActivationKind::Evaluated);
        assert!(parent_rows[0].2.is_none());
        assert!(
            activations
                .iter()
                .filter(|(name, _, _)| {
                    name.contains("instantiated-module-extension-repositories:")
                        || name.contains("validated-module-extension-repositories:")
                })
                .all(|(_, _, batch)| batch.is_none())
        );
        let prints = activations
            .iter()
            .filter(|(name, _, _)| name.starts_with("observed-"))
            .filter_map(|(_, _, batch)| batch.as_ref())
            .flat_map(EventBatch::events)
            .filter_map(|event| match event {
                EvaluationEvent::StarlarkPrint { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(prints, ["load", "invoke-first", "invoke-second"]);
        drop(activations);

        let warm_tracker = Arc::new(ValidationTracker::default());
        let mut warm_tx =
            transaction_with_tracker(&dice, module, extension, true, warm_tracker.clone()).await;
        let warm = warm_tx.compute(&observed_key).await.unwrap();
        assert!(HostValidatedModuleExtensionRepositoriesObservationKey::equality(&observed, &warm));
        assert!(Arc::ptr_eq(
            validation_carrier.result(),
            observed_carrier(&warm).result()
        ));
        assert!(
            warm_tracker
                .activations
                .lock()
                .unwrap()
                .iter()
                .any(|(name, kind, batch)| name == &observed_key.to_string()
                    && *kind == ActivationKind::Reused
                    && batch.is_none())
        );
        assert!(
            warm_tracker
                .activations
                .lock()
                .unwrap()
                .iter()
                .all(|(_, _, batch)| batch.is_none())
        );
    }

    #[tokio::test]
    async fn observed_validation_lifecycle_cancellation_and_nonactivation() {
        let base_module = module_for_root("consumer", "use_repo(e, local='first')", "");
        let import_b = module_for_root("consumer", "use_repo(e, local='missing')", "");
        let override_b = module_for_root("consumer", "", "inject_repo(e, first='consumer')");
        let generated_b = EXTENSION.replace("name='first'", "name='renamed'");
        let same_semantic = format!("{base_module}\n");
        let dice = crate::canonical_repository_route_tests::tests::builtin_graph_dice();
        let workspace = NormalizedAbsolutePath::new(WORKSPACE).unwrap();
        let key = HostValidatedModuleExtensionRepositoriesObservationKey::new_with_scope(
            workspace.clone(),
            slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
        );
        let mut held = Vec::new();
        for (module, extension) in [
            (base_module.as_str(), EXTENSION),
            (import_b.as_str(), EXTENSION),
            (base_module.as_str(), EXTENSION),
            (override_b.as_str(), EXTENSION),
            (base_module.as_str(), EXTENSION),
            (base_module.as_str(), generated_b.as_str()),
            (base_module.as_str(), EXTENSION),
            (same_semantic.as_str(), EXTENSION),
        ] {
            let mut transaction = transaction_untracked(&dice, module, extension, true).await;
            let global = transaction.compute(&PathObservationEpochKey).await.unwrap();
            let value = transaction.compute(&key).await.unwrap();
            let carrier = observed_carrier(&value).dupe();
            let child = transaction
                .compute(
                    &HostInstantiatedModuleExtensionRepositoriesObservationKey::new_with_scope(
                        workspace.clone(),
                        slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
                    ),
                )
                .await
                .unwrap();
            let SourcePreparationOutcome::Complete(Ok(child)) = child else {
                panic!("observed instantiation child must complete")
            };
            assert_eq!(carrier.observations(), child.observations());
            for (demand, result) in carrier.observations().observations() {
                assert_eq!(result.as_ref(), global.get(demand).unwrap().as_ref());
            }
            held.push(carrier);
        }
        for (a, b, restored) in [(0, 1, 2), (2, 3, 4), (4, 5, 6)] {
            assert_ne!(held[a].result(), held[b].result());
            assert_eq!(held[a].result(), held[restored].result());
            assert_eq!(held[a], held[restored]);
        }
        assert!(matches!(
            held[1].result().as_ref(),
            Err(HostValidatedGeneratedRepositorySpecsError {
                inner: PrivateValidationError::Validation {
                    validated: 0,
                    current,
                    offender: HostModuleExtensionValidationOffender::Import(import),
                    error: HostModuleExtensionValidationError::MissingImport,
                    ..
                }
            }) if current.parts().0.validation_parts().0[0] == *import
                && import.parts().1 == "missing"
        ));
        assert!(matches!(
            held[3].result().as_ref(),
            Err(HostValidatedGeneratedRepositorySpecsError {
                inner: PrivateValidationError::Validation {
                    predecessor,
                    validated: 0,
                    current,
                    offender: HostModuleExtensionValidationOffender::Override(row),
                    error: HostModuleExtensionValidationError::InjectCollision,
                }
            }) if current.parts().0 == &predecessor.parts().0.invoked[0].request
                && current.parts().0.validation_parts().1[0] == *row
                && row.parts().0 == "first"
                && row.parts().1.as_str().is_empty()
        ));
        assert!(matches!(
            held[5].result().as_ref(),
            Err(HostValidatedGeneratedRepositorySpecsError {
                inner: PrivateValidationError::Validation {
                    offender: HostModuleExtensionValidationOffender::Import(import),
                    error: HostModuleExtensionValidationError::MissingImport,
                    ..
                }
            }) if import.parts().1 == "first"
        ));
        assert_eq!(held[0].result(), held[7].result());
        assert_ne!(held[0].observations(), held[7].observations());

        let tracker = Arc::new(ValidationTracker::default());
        let mut warm_tx =
            transaction_with_tracker(&dice, &base_module, EXTENSION, true, tracker.clone()).await;
        let first = observed_carrier(&warm_tx.compute(&key).await.unwrap()).dupe();
        tracker.activations.lock().unwrap().clear();
        tracker.dependencies.lock().unwrap().clear();
        let repeated = observed_carrier(&warm_tx.compute(&key).await.unwrap()).dupe();
        assert!(Arc::ptr_eq(first.result(), repeated.result()));
        assert!(
            tracker
                .activations
                .lock()
                .unwrap()
                .iter()
                .any(|(name, kind, batch)| name == &key.to_string()
                    && *kind == ActivationKind::Reused
                    && batch.is_none())
        );

        let cancel_dice = crate::canonical_repository_route_tests::tests::builtin_graph_dice();
        let cancel_tracker = Arc::new(ValidationTracker::default());
        let mut cancelled = transaction_with_tracker(
            &cancel_dice,
            &base_module,
            EXTENSION,
            true,
            cancel_tracker.clone(),
        )
        .await;
        let mut future = Box::pin(cancelled.compute(&key));
        std::future::poll_fn(|context| {
            assert!(std::future::Future::poll(future.as_mut(), context).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
        drop(future);
        assert!(
            cancel_tracker
                .activations
                .lock()
                .unwrap()
                .iter()
                .all(|(name, _, _)| name != &key.to_string())
        );
        assert!(
            cancel_tracker
                .dependencies
                .lock()
                .unwrap()
                .iter()
                .all(|(name, _)| name != &key.to_string())
        );

        let mut recovery = transaction_with_tracker(
            &cancel_dice,
            &base_module,
            EXTENSION,
            true,
            cancel_tracker.clone(),
        )
        .await;
        let global = recovery.compute(&PathObservationEpochKey).await.unwrap();
        let recovered = observed_carrier(&recovery.compute(&key).await.unwrap()).dupe();
        assert_eq!(recovered.result(), held[0].result());
        for (demand, result) in recovered.observations().observations() {
            assert_eq!(result.as_ref(), global.get(demand).unwrap().as_ref());
        }
        let legacy = HostValidatedModuleExtensionRepositoriesKey::new_with_scope(
            workspace,
            slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
        )
        .to_string();
        let activations = cancel_tracker.activations.lock().unwrap();
        let dependencies = cancel_tracker.dependencies.lock().unwrap();
        assert!(activations.iter().all(|(name, _, _)| name != &legacy));
        assert!(dependencies.iter().all(|(name, children)| {
            name != &legacy && children.iter().all(|child| child != &legacy)
        }));
        for forbidden in [
            "host-root-repository-mapping:",
            "host-generated-repository-definition:",
            "host-canonical-selected-module-definition:",
            "host-canonical-repository",
        ] {
            assert!(
                activations
                    .iter()
                    .all(|(name, _, _)| !name.contains(forbidden))
            );
            assert!(dependencies.iter().all(|(name, children)| {
                !name.contains(forbidden) && children.iter().all(|child| !child.contains(forbidden))
            }));
        }
    }
}
