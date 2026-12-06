//! Fixed bridge into the trusted input-image read/copy kernels. No directory
//! File/raw descriptor or generic IO callback is returned to source consumers.
use super::*;
use crate::runtime::input_image::InputImageCaptureError;
use crate::runtime::input_image::ScopedImageSource;

impl RepositoryPhysicalRoot {
    pub(in crate::runtime) fn image_source(
        self: &Arc<Self>,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<ScopedImageSource, InputImageCaptureError> {
        self.check_origin(scope, active)
            .map_err(|_| InputImageCaptureError::Cancelled)?;
        // The source keeps one duplicate of the attested directory. Component
        // walks and copy scratch have their own shorter reservation.
        let credit = self
            .resources
            .reserve(std::mem::size_of::<ScopedImageSource>(), 1, 0)
            .map_err(|_| InputImageCaptureError::LimitExceeded)?;
        let read = self.read_view().map_err(|error| match error {
            PhysicalRootError::Resource => InputImageCaptureError::LimitExceeded,
            _ => InputImageCaptureError::StaleSource,
        })?;
        read.validate()
            .map_err(|_| InputImageCaptureError::StaleSource)?;
        let file = read.file().try_clone()?;
        self.validate_image_directory(&file, scope, active)?;
        ScopedImageSource::from_physical(file, self.clone(), scope.clone(), credit)
    }

    pub(in crate::runtime) fn reserve_image_read(
        &self,
    ) -> Result<ResourceCredit, InputImageCaptureError> {
        // Pay the existing component-walk, dirent and file-copy overlap before
        // opening any working descriptors. The source pin has its own credit.
        self.resources
            .reserve(IO_SCRATCH, 7, 0)
            .map_err(|_| InputImageCaptureError::LimitExceeded)
    }

    pub(in crate::runtime) fn validate_image_directory(
        &self,
        file: &File,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<(), InputImageCaptureError> {
        self.check_origin(scope, active)
            .map_err(|_| InputImageCaptureError::Cancelled)?;
        let original_flags = self
            .validated_backing_flags()
            .map_err(|_| InputImageCaptureError::StaleSource)?;
        let (identity, view_flags) = self
            .backing_for_view(file)
            .map_err(|_| InputImageCaptureError::StaleSource)?;
        if identity != self.file_identity() {
            return Err(InputImageCaptureError::StaleSource);
        }
        if self.frozen_archive_quota.is_some() {
            for flags in [original_flags, view_flags] {
                mount_lease::readonly::validate_flags(flags)
                    .map_err(|_| InputImageCaptureError::StaleSource)?;
            }
        }
        self.check_origin(scope, active)
            .map_err(|_| InputImageCaptureError::Cancelled)
    }
}
