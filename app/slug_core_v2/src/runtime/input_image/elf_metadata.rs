//! Authenticated ELF wire facts through an already declared image member.
use slug_workspace_v2::ElfMetadataOutcome;
use slug_workspace_v2::ElfMetadataPolicy;
use slug_workspace_v2::ElfSourceDigestBinding;
use slug_workspace_v2::ImageChargedPath;
use slug_workspace_v2::ImageObservationData;
use slug_workspace_v2::ImageObservationOperation;
use slug_workspace_v2::ImageObservationResult;
use slug_workspace_v2::InputImageEntryKind;
use slug_workspace_v2::ObservedInputImage;
use slug_workspace_v2::PathObservationDemand;
use slug_workspace_v2::PathObservationOperation;
use slug_workspace_v2::PathObservationResult;
use slug_workspace_v2::PathOperationResult;
use slug_workspace_v2::VerifiedElfMetadata;

use super::InputImageCaptureError;
use super::ScopedImageSource;
use super::WorkspaceImageResources;

#[cfg(target_os = "linux")]
mod parser;
#[cfg(target_os = "linux")]
mod proof;
#[cfg(all(test, target_os = "linux"))]
mod tests;

/// The normal bridge mints this only after current image compute/selection.
/// No caller path, expected hash or previously captured stage is authority.
pub(in crate::runtime) struct AuthorizedElfObservation {
    source: ScopedImageSource,
    certificate: ObservedInputImage,
    file: ImageChargedPath,
    policy: ElfMetadataPolicy,
    digest: ElfSourceDigestBinding,
    mode: u32,
}

impl AuthorizedElfObservation {
    // The declared batch retains this same source for both ELF and ordinary
    // image rows; borrowing never creates another scope or source factory call.
    pub(in crate::runtime) fn source(&self) -> &ScopedImageSource {
        &self.source
    }

    pub(in crate::runtime) fn new(
        source: ScopedImageSource,
        certificate: ObservedInputImage,
        file: ImageChargedPath,
        policy: ElfMetadataPolicy,
        resources: &WorkspaceImageResources,
    ) -> Result<Self, InputImageCaptureError> {
        if source.namespace != certificate.namespace()
            || &source.anchor != certificate.anchor_root()
            || !certificate
                .source_root()
                .as_path()
                .starts_with(source.anchor.as_path())
            || !file
                .as_path()
                .starts_with(certificate.source_root().as_path())
            || !certificate.same_budget(resources.descriptor_budget())
            || !file.same_budget(resources.descriptor_budget())
        {
            return Err(InputImageCaptureError::Unauthorized);
        }
        let index = certificate
            .entries()
            .binary_search_by(|entry| entry.path().as_path().cmp(file.as_path()))
            .map_err(|_| InputImageCaptureError::Unauthorized)?;
        let entry = &certificate.entries()[index];
        let InputImageEntryKind::RegularFile(digest) = entry.kind() else {
            return Err(InputImageCaptureError::Unauthorized);
        };
        let mode = entry.mode();
        if digest.size_bytes() > certificate.policy().limits().max_file_bytes {
            return Err(InputImageCaptureError::Unauthorized);
        }
        Ok(Self {
            source,
            certificate,
            file,
            policy,
            digest: ElfSourceDigestBinding::from_digest(digest),
            mode,
        })
    }
}

pub(in crate::runtime) struct ElfObservationBatch<'a> {
    sources: [Option<&'a AuthorizedElfObservation>; 3],
    resources: &'a WorkspaceImageResources,
    active: &'a dyn Fn() -> bool,
}

impl ElfObservationBatch<'_> {
    fn verify_frontiers(&self) -> Result<(), InputImageCaptureError> {
        for (index, authorized) in self.sources.iter().enumerate() {
            let Some(authorized) = authorized else {
                continue;
            };
            authorized.source.check_current_anchor(self.active)?;
            let covered = self.sources[..index].iter().flatten().any(|previous| {
                previous.certificate == authorized.certificate
                    && crate::runtime::path_observation::same_open_directory(
                        &previous.source.root,
                        &authorized.source.root,
                    )
            });
            if !covered {
                super::capture::verify_frontier(
                    &authorized.source,
                    &authorized.certificate,
                    self.resources,
                    self.active,
                )?;
            }
        }
        Ok(())
    }

    /// Each returned row was physically reobserved at batch entry and must
    /// still agree at exit. The chosen declaration must own that exact row.
    pub(in crate::runtime) fn verified_row(
        &self,
        index: usize,
        demand: &PathObservationDemand,
    ) -> Option<PathObservationResult> {
        let authorized = self.sources.get(index).copied().flatten()?;
        Some(
            authorized
                .certificate
                .observations()
                .get(demand)?
                .as_ref()
                .clone(),
        )
    }

    pub(in crate::runtime) fn observe(
        &self,
        index: usize,
        demand: &PathObservationDemand,
    ) -> Result<PathObservationResult, InputImageCaptureError> {
        let authorized = self
            .sources
            .get(index)
            .copied()
            .flatten()
            .ok_or(InputImageCaptureError::Unauthorized)?;
        observe_in_frontier(authorized, demand, self.resources, self.active)
    }
}

/// Hold the exact current frontiers through the entire declared observation
/// batch. Each executable still earns its own descriptor and full-byte proof.
pub(in crate::runtime) fn observe_elf_batch<R, E>(
    sources: [Option<&AuthorizedElfObservation>; 3],
    resources: &WorkspaceImageResources,
    active: &dyn Fn() -> bool,
    map_error: impl Fn(InputImageCaptureError) -> E,
    observe: impl FnOnce(&ElfObservationBatch<'_>) -> Result<R, E>,
) -> Result<R, E> {
    let batch = ElfObservationBatch {
        sources,
        resources,
        active,
    };
    batch.verify_frontiers().map_err(&map_error)?;
    let observed = observe(&batch)?;
    batch.verify_frontiers().map_err(&map_error)?;
    Ok(observed)
}

fn observe_in_frontier(
    authorized: &AuthorizedElfObservation,
    demand: &PathObservationDemand,
    resources: &WorkspaceImageResources,
    active: &dyn Fn() -> bool,
) -> Result<PathObservationResult, InputImageCaptureError> {
    if !active() {
        return Err(InputImageCaptureError::Cancelled);
    }
    let PathObservationOperation::InputImage(request) = demand.operation() else {
        return Err(InputImageCaptureError::Unauthorized);
    };
    let ImageObservationOperation::BoundedElfMetadata {
        expected_digest,
        policy,
    } = request.operation()
    else {
        return Err(InputImageCaptureError::Unauthorized);
    };
    if demand.namespace() != authorized.source.namespace
        || demand.path().as_path() != authorized.file.as_path()
        || request.scope_anchor_root() != &authorized.source.anchor
        || expected_digest != authorized.digest
        || policy != authorized.policy
        || !request.same_budget(resources.descriptor_budget())
        || !demand
            .image_path()
            .is_some_and(|path| path.same_budget(resources.descriptor_budget()))
        || !authorized
            .certificate
            .same_budget(resources.descriptor_budget())
    {
        return Err(InputImageCaptureError::Unauthorized);
    }
    #[cfg(target_os = "linux")]
    {
        authorized.source.check_current_anchor(active)?;
        let read = authorized.source.admit_read()?;
        let root = read.root();
        let relative = authorized
            .file
            .as_path()
            .strip_prefix(authorized.source.anchor.as_path())
            .map_err(|_| InputImageCaptureError::Unauthorized)?;
        let before = super::linux::fs::lstat(root, relative)?;
        let file = super::linux::fs::regular(root, relative)?;
        let opened = super::linux::fd_stat(&file)?;
        if !same_stat(&before, &opened)
            || opened.st_size < 0
            || opened.st_size as u64 != expected_digest.size_bytes()
            || opened.st_mode & 0o7777 != authorized.mode
        {
            return Err(InputImageCaptureError::StaleSource);
        }
        let verified = authenticate_reader(
            &file,
            expected_digest,
            policy,
            resources.descriptor_budget(),
            active,
        )?;
        let after = super::linux::fd_stat(&file)?;
        let named = super::linux::fs::lstat(root, relative)?;
        if !same_stat(&before, &after) || !same_stat(&after, &named) {
            return Err(InputImageCaptureError::StaleSource);
        }
        authorized.source.check_current_anchor(active)?;
        if !active() {
            return Err(InputImageCaptureError::Cancelled);
        }
        let result_credit = resources.descriptor_budget().try_reserve(256)?;
        let result = ImageObservationResult::new(
            demand.image_path().expect("validated charged path").clone(),
            request,
            ImageObservationData::ElfMetadata(PathOperationResult::Present(verified)),
            result_credit,
        )?;
        if !active() {
            return Err(InputImageCaptureError::Cancelled);
        }
        Ok(PathObservationResult::InputImage(result))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (expected_digest, policy);
        Err(InputImageCaptureError::UnsupportedPlatform)
    }
}

#[cfg(target_os = "linux")]
fn same_stat(left: &libc::stat, right: &libc::stat) -> bool {
    left.st_dev == right.st_dev
        && left.st_ino == right.st_ino
        && left.st_mode == right.st_mode
        && left.st_size == right.st_size
        && left.st_mtime == right.st_mtime
        && left.st_mtime_nsec == right.st_mtime_nsec
        && left.st_ctime == right.st_ctime
        && left.st_ctime_nsec == right.st_ctime_nsec
}

/// Private validated scratch fulfillment borrows immutable producer bytes. This
/// helper grants no path, namespace, repository or process authority.
pub(in crate::runtime) fn authenticate_elf_bytes(
    bytes: &[u8],
    expected: ElfSourceDigestBinding,
    policy: ElfMetadataPolicy,
    budget: &slug_workspace_v2::ImageDescriptorBudget,
    active: &dyn Fn() -> bool,
) -> Result<VerifiedElfMetadata, InputImageCaptureError> {
    #[cfg(target_os = "linux")]
    {
        struct Slice<'a>(&'a [u8]);
        impl proof::ReadAt for Slice<'_> {
            fn read_at(&self, destination: &mut [u8], offset: u64) -> std::io::Result<usize> {
                #[cfg(test)]
                BORROWED_ELF_READS.with(|reads| reads.set(reads.get().saturating_add(1)));
                let offset = usize::try_from(offset)
                    .map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
                let source = self
                    .0
                    .get(offset..)
                    .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::UnexpectedEof))?;
                let count = destination.len().min(source.len());
                destination[..count].copy_from_slice(&source[..count]);
                Ok(count)
            }
        }
        if bytes.len() as u64 != expected.size_bytes() {
            return Err(InputImageCaptureError::StaleSource);
        }
        authenticate_reader(&Slice(bytes), expected, policy, budget, active)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (bytes, expected, policy, budget, active);
        Err(InputImageCaptureError::UnsupportedPlatform)
    }
}

#[cfg(target_os = "linux")]
fn authenticate_reader(
    reader: &dyn proof::ReadAt,
    expected: ElfSourceDigestBinding,
    policy: ElfMetadataPolicy,
    budget: &slug_workspace_v2::ImageDescriptorBudget,
    active: &dyn Fn() -> bool,
) -> Result<VerifiedElfMetadata, InputImageCaptureError> {
    let mut credit = budget.try_reserve(512)?;
    let mut proof = proof::ProofReader::new(reader, expected.size_bytes(), policy, budget, active)?;
    let tentative = parser::parse(&mut proof, policy, &mut credit)?;
    proof.verify(expected)?;
    if matches!(&tentative, ElfMetadataOutcome::Rejected(_)) {
        drop(credit);
        credit = budget.try_reserve(512)?;
    }
    if !active() {
        return Err(InputImageCaptureError::Cancelled);
    }
    Ok(VerifiedElfMetadata::new(
        expected, policy, tentative, credit,
    )?)
}

#[cfg(test)]
thread_local! {
    static BORROWED_ELF_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
#[cfg(test)]
pub(in crate::runtime) fn test_reset_borrowed_read_count() {
    BORROWED_ELF_READS.with(|reads| reads.set(0));
}
#[cfg(test)]
pub(in crate::runtime) fn test_borrowed_read_count() -> usize {
    BORROWED_ELF_READS.with(std::cell::Cell::get)
}
