//! Native, scoped image I/O. A selector is never filesystem authority.

use std::fmt;
use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;

use dupe::Dupe;
use slug_workspace_v2::BudgetedImageBlock;
use slug_workspace_v2::ImageDescriptorBudget;
use slug_workspace_v2::ImageDescriptorBudgetError;
use slug_workspace_v2::NormalizedAbsolutePath;
use slug_workspace_v2::PathObservationDemand;
use slug_workspace_v2::PathObservationNamespace;
use slug_workspace_v2::PathObservationResult;
use tempfile::TempDir;

mod capture;
#[cfg(target_os = "linux")]
pub(super) mod elf_metadata;
mod file_capture;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(all(test, target_os = "linux"))]
mod tests;
pub(super) use capture::AuthorizedObservedInputImage;
pub(super) use capture::CapturedInputImageLease;
pub(super) use capture::PreparedInputImageStage;
pub(super) use capture::capture_input_image;
pub(super) use capture::capture_prepared_input_image;
pub(super) use capture::capture_prepared_input_image_retaining;
pub(super) use capture::prepare_input_image_stage;
pub(super) use capture::prepare_input_image_stage_in;
pub(super) use capture::verify_frontier;
pub(super) use file_capture::CapturedInputLeafLease;
pub(super) use file_capture::capture_prepared_input_file;
pub(super) use file_capture::capture_prepared_input_file_retaining;
pub(super) use file_capture::capture_prepared_input_symlink_retaining;
#[cfg(target_os = "linux")]
pub(super) use linux::fs::read_link_into;
#[cfg(all(test, target_os = "linux"))]
pub(super) use tests::observe_certificate_from;

#[derive(Debug)]
pub(super) enum InputImageCaptureError {
    Unauthorized,
    Cancelled,
    StaleSource,
    UnsupportedPlatform,
    LimitExceeded,
    DescriptorBudget(ImageDescriptorBudgetError),
    LogicalByteBudget,
    Io(io::Error),
}

impl fmt::Display for InputImageCaptureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "input image I/O: {error}"),
            _ => write!(f, "input image capture: {self:?}"),
        }
    }
}
impl std::error::Error for InputImageCaptureError {}
impl From<io::Error> for InputImageCaptureError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}
impl From<ImageDescriptorBudgetError> for InputImageCaptureError {
    fn from(value: ImageDescriptorBudgetError) -> Self {
        Self::DescriptorBudget(value)
    }
}

/// One private parent created before the command observes source ancestors.
/// Subsequent checkpoints can replace staging children without changing those
/// ancestor observations. Each child pins the parent across lease promotion.
#[derive(Clone, Dupe)]
pub(super) struct CaptureStageParent(BudgetedImageBlock<TempDir>);

impl CaptureStageParent {
    #[cfg(target_os = "linux")]
    pub(super) fn new(resources: &WorkspaceImageResources) -> Result<Self, InputImageCaptureError> {
        use std::os::unix::fs::PermissionsExt;

        let credit = resources.descriptor_budget().try_reserve(4096 + 256)?;
        let parent = tempfile::Builder::new()
            .prefix("slug-source-stages-")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()?;
        Ok(Self(credit.freeze(parent)?))
    }
}

pub(super) struct CaptureStageDirectory {
    directory: TempDir,
    _parent: Option<CaptureStageParent>,
}

impl CaptureStageDirectory {
    pub(super) fn new(prefix: &str, parent: Option<&CaptureStageParent>) -> io::Result<Self> {
        let mut builder = tempfile::Builder::new();
        builder.prefix(prefix);
        let directory = match parent {
            Some(parent) => builder.tempdir_in(parent.0.get().path()),
            None => builder.tempdir(),
        }?;
        Ok(Self {
            directory,
            _parent: parent.map(Dupe::dupe),
        })
    }

    pub(super) fn path(&self) -> &Path {
        self.directory.path()
    }

    pub(super) fn close(self) -> io::Result<()> {
        self.directory.close()
    }
}

struct LogicalByteBudget {
    limit: u64,
    used: AtomicU64,
}

/// Workspace-owned services. Limits affect readiness, never image identity.
#[derive(Clone, Dupe)]
pub(super) struct WorkspaceImageResources {
    descriptor: ImageDescriptorBudget,
    logical: Arc<LogicalByteBudget>,
}

impl WorkspaceImageResources {
    pub(super) fn new(descriptor: ImageDescriptorBudget, logical_byte_limit: u64) -> Self {
        Self {
            descriptor,
            logical: Arc::new(LogicalByteBudget {
                limit: logical_byte_limit,
                used: AtomicU64::new(0),
            }),
        }
    }
    pub(super) fn descriptor_budget(&self) -> &ImageDescriptorBudget {
        &self.descriptor
    }
    pub(in crate::runtime) fn reserve_logical(
        &self,
        bytes: u64,
    ) -> Result<LogicalByteReservation, InputImageCaptureError> {
        let mut used = self.logical.used.load(Ordering::Acquire);
        loop {
            let next = used
                .checked_add(bytes)
                .filter(|next| *next <= self.logical.limit)
                .ok_or(InputImageCaptureError::LogicalByteBudget)?;
            match self.logical.used.compare_exchange_weak(
                used,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    return Ok(LogicalByteReservation {
                        budget: self.logical.clone(),
                        bytes,
                    });
                }
                Err(actual) => used = actual,
            }
        }
    }
    #[cfg(test)]
    pub(in crate::runtime) fn logical_bytes_used(&self) -> u64 {
        self.logical.used.load(Ordering::Acquire)
    }
}

pub(in crate::runtime) struct LogicalByteReservation {
    budget: Arc<LogicalByteBudget>,
    bytes: u64,
}
impl Drop for LogicalByteReservation {
    fn drop(&mut self) {
        self.budget.used.fetch_sub(self.bytes, Ordering::AcqRel);
    }
}

/// Only the materializer's validated factory may construct a source. The FD
/// anchors every operation; the pin keeps a selected immutable source alive.
enum ImageSourcePin {
    Named(Option<Arc<TempDir>>),
    Legacy(Arc<super::repository_io::physical_roots::LegacyRootOwner>),
    #[cfg(target_os = "linux")]
    Physical {
        root: Arc<super::repository_physical_root::RepositoryPhysicalRoot>,
        scope: Arc<super::repository_io::source_service::SourceServiceScope>,
        // Source File closes before root and then lifetime credit retire.
        _credit: super::repository_physical_root::ResourceCredit,
    },
}
pub(super) struct ScopedImageSource {
    namespace: PathObservationNamespace,
    anchor: NormalizedAbsolutePath,
    root: File,
    _pin: ImageSourcePin,
}

/// Held through one synchronous walk or copy. Every physical reader prepays
/// its own working descriptors until all files opened by that reader close.
#[cfg(target_os = "linux")]
struct ImageRead<'a> {
    source: &'a ScopedImageSource,
    _credit: Option<super::repository_physical_root::ResourceCredit>,
}

#[cfg(target_os = "linux")]
impl ImageRead<'_> {
    fn root(&self) -> &File {
        &self.source.root
    }
}

impl ScopedImageSource {
    #[cfg(target_os = "linux")]
    fn admit_read(&self) -> Result<ImageRead<'_>, InputImageCaptureError> {
        let credit = match &self._pin {
            ImageSourcePin::Physical { root, .. } => Some(root.reserve_image_read()?),
            _ => None,
        };
        Ok(ImageRead {
            source: self,
            _credit: credit,
        })
    }

    #[cfg(target_os = "linux")]
    pub(super) fn from_physical(
        file: File,
        root: Arc<super::repository_physical_root::RepositoryPhysicalRoot>,
        scope: Arc<super::repository_io::source_service::SourceServiceScope>,
        credit: super::repository_physical_root::ResourceCredit,
    ) -> Result<Self, InputImageCaptureError> {
        let source = Self {
            namespace: root.anchor().namespace(),
            anchor: root.anchor().root().clone(),
            root: file,
            _pin: ImageSourcePin::Physical {
                root,
                scope,
                _credit: credit,
            },
        };
        source.check_current_anchor(&|| true)?;
        Ok(source)
    }
    pub(super) fn from_legacy(
        namespace: PathObservationNamespace,
        anchor: NormalizedAbsolutePath,
        file: File,
        owner: Arc<super::repository_io::physical_roots::LegacyRootOwner>,
    ) -> Result<Self, InputImageCaptureError> {
        let mut source = Self::new(namespace, anchor, file, None)?;
        source._pin = ImageSourcePin::Legacy(owner);
        Ok(source)
    }

    pub(super) fn new(
        namespace: PathObservationNamespace,
        anchor: NormalizedAbsolutePath,
        root: File,
        pin: Option<Arc<TempDir>>,
    ) -> Result<Self, InputImageCaptureError> {
        #[cfg(target_os = "linux")]
        {
            let opened = linux::fd_stat(&root)?;
            let named = linux::fd_stat(&open_image_anchor(&anchor)?)?;
            if opened.st_mode & libc::S_IFMT != libc::S_IFDIR
                || opened.st_dev != named.st_dev
                || opened.st_ino != named.st_ino
            {
                return Err(InputImageCaptureError::StaleSource);
            }
            Ok(Self {
                namespace,
                anchor,
                root,
                _pin: ImageSourcePin::Named(pin),
            })
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (namespace, anchor, root, pin);
            Err(InputImageCaptureError::UnsupportedPlatform)
        }
    }

    pub(super) fn observe(
        &self,
        demand: &PathObservationDemand,
        budget: &ImageDescriptorBudget,
        active: &dyn Fn() -> bool,
    ) -> Result<PathObservationResult, InputImageCaptureError> {
        if !active() {
            return Err(InputImageCaptureError::Cancelled);
        }
        let slug_workspace_v2::PathObservationOperation::InputImage(request) = demand.operation()
        else {
            return Err(InputImageCaptureError::Unauthorized);
        };
        // ELF metadata requires current certified-file membership, not the
        // generic scoped source capability. Reject before anchor I/O.
        if matches!(
            request.operation(),
            slug_workspace_v2::ImageObservationOperation::BoundedElfMetadata { .. }
        ) {
            return Err(InputImageCaptureError::Unauthorized);
        }
        if demand.namespace() != self.namespace
            || request.scope_anchor_root() != &self.anchor
            || !request.same_budget(budget)
            || !demand.path().as_path().starts_with(self.anchor.as_path())
            || !demand
                .image_path()
                .is_some_and(|path| path.same_budget(budget))
        {
            return Err(InputImageCaptureError::Unauthorized);
        }
        #[cfg(target_os = "linux")]
        {
            self.check_current_anchor(active)?;
            let read = self.admit_read()?;
            let result = linux::observe(&read, demand, request, budget, active)?;
            self.check_current_anchor(active)?;
            Ok(result)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (request, budget);
            Err(InputImageCaptureError::UnsupportedPlatform)
        }
    }

    fn check_current_anchor(
        &self,
        active: &dyn Fn() -> bool,
    ) -> Result<(), InputImageCaptureError> {
        if !active() {
            return Err(InputImageCaptureError::Cancelled);
        }
        #[cfg(target_os = "linux")]
        {
            if let ImageSourcePin::Physical { root, scope, .. } = &self._pin {
                if self.namespace != root.anchor().namespace()
                    || &self.anchor != root.anchor().root()
                {
                    return Err(InputImageCaptureError::Unauthorized);
                }
                return root.validate_image_directory(&self.root, scope, active);
            }
            let opened = linux::fd_stat(&self.root)?;
            let named = linux::fd_stat(&open_image_anchor(&self.anchor)?)?;
            if opened.st_dev != named.st_dev || opened.st_ino != named.st_ino {
                return Err(InputImageCaptureError::StaleSource);
            }
            Ok(())
        }
        #[cfg(not(target_os = "linux"))]
        {
            Err(InputImageCaptureError::UnsupportedPlatform)
        }
    }
}

/// The factory first validates the semantic scope, then opens every ancestor
/// without following links. An anchor spelling alone cannot grant authority.
pub(super) fn open_image_anchor(
    anchor: &NormalizedAbsolutePath,
) -> Result<File, InputImageCaptureError> {
    #[cfg(test)]
    IMAGE_ANCHOR_OPENS.with(|opens| opens.set(opens.get() + 1));
    #[cfg(target_os = "linux")]
    {
        Ok(linux::open_anchor(anchor.as_path())?)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = anchor;
        Err(InputImageCaptureError::UnsupportedPlatform)
    }
}

// Factories and current-anchor checks run synchronously on the native caller.
// Count attempts at their common I/O boundary, including refused named opens.
#[cfg(test)]
thread_local! {
    static IMAGE_ANCHOR_OPENS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
#[cfg(test)]
pub(super) fn test_reset_anchor_open_count() {
    IMAGE_ANCHOR_OPENS.with(|opens| opens.set(0));
}
#[cfg(test)]
pub(super) fn test_anchor_open_count() -> usize {
    IMAGE_ANCHOR_OPENS.with(std::cell::Cell::get)
}
