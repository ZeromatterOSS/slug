//! Independent scoped codec allocation reservations. No source authority or
//! graph computation is introduced by this bank.
use std::sync::Arc;

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
use super::RetainedSourceReservationSite;
use super::SourceServiceError;
use super::SourceServiceScope;
use super::SourceTimeoutOrigin;

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
#[path = "xz_allocator.rs"]
mod xz_allocator;
#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
#[path = "xz_decoder.rs"]
mod xz_decoder;
#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
pub(in crate::runtime) use xz_decoder::SourceXzDecoder;
#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
pub(in crate::runtime) use xz_decoder::XZ_DECODER_MEMORY_LIMIT;

enum DecoderReservationKind {
    #[cfg(any(
        test,
        not(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))
    ))]
    Generic,
    Gzip,
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    Xz,
}

// The checked-in Cargo and crate_universe graphs use flate2 1.1.9's
// sole zlib-rs 0.6.8 backend (rust-allocator). Requalify this bound on
// a backend or pin change. Its InflateAllocOffsets allocates one block:
// a 64-byte-aligned State, a 32 KiB window with 64 bytes SIMD padding,
// and 64 bytes alignment allowance. State's five arrays are 14,240 bytes;
// the remaining fields and padding fit within the rest of 16 KiB.
// Concatenated-member reset reuses the same block.
#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
const GZIP_NATIVE_DECODER_BYTES: usize = 16 * 1024 + 32 * 1024 + 2 * 64;

impl SourceServiceScope {
    pub(in crate::runtime) const GZIP_DECODER_BYTES: usize = 64 * 1024;

    #[cfg(any(
        test,
        not(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))
    ))]
    pub(in crate::runtime) fn reserve_decoder(
        self: &Arc<Self>,
        bytes: usize,
    ) -> Result<SourceDecoderReservation, SourceServiceError> {
        self.reserve_decoder_inner(bytes, DecoderReservationKind::Generic)
    }

    #[cfg_attr(
        all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ),
        track_caller
    )]
    pub(in crate::runtime) fn reserve_gzip_decoder(
        self: &Arc<Self>,
    ) -> Result<SourceDecoderReservation, SourceServiceError> {
        self.reserve_decoder_inner(Self::GZIP_DECODER_BYTES, DecoderReservationKind::Gzip)
    }

    // The closed XZ owner replaces the native allowance debit with
    // individually prepaid callback allocations. This is not a caller mode.
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    fn reserve_xz_decoder_allowance(
        self: &Arc<Self>,
        bytes: usize,
    ) -> Result<SourceDecoderReservation, SourceServiceError> {
        self.reserve_decoder_inner(bytes, DecoderReservationKind::Xz)
    }

    #[cfg_attr(
        all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ),
        track_caller
    )]
    fn reserve_decoder_inner(
        self: &Arc<Self>,
        bytes: usize,
        _kind: DecoderReservationKind,
    ) -> Result<SourceDecoderReservation, SourceServiceError> {
        let mut state = self.state();
        self.check_acquisition_locked(&mut state)?;
        let next = state.counters.live_decoder_bytes.checked_add(bytes);
        let Some(next) = next.filter(|next| *next <= self.limits.live_decoder_bytes) else {
            let first = Self::poison_locked(
                &mut state,
                SourceServiceError::DecoderLimit,
                SourceTimeoutOrigin::unattributed(),
            );
            drop(state);
            self.cancelled.send_replace(true);
            return Err(first);
        };
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        let native_bytes = match _kind {
            #[cfg(test)]
            DecoderReservationKind::Generic => bytes,
            DecoderReservationKind::Gzip => GZIP_NATIVE_DECODER_BYTES,
            DecoderReservationKind::Xz => 0,
        };
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        let command_credit = match native_bytes
            .checked_add(std::mem::size_of::<SourceDecoderReservation>())
            .ok_or(SourceServiceError::Allocation)
            .and_then(|bytes| self.reserve_command_bytes(bytes))
        {
            Ok(credit) => credit,
            Err(error) => {
                // Acquisition checked the scope before this reservation ran.
                if matches!(_kind, DecoderReservationKind::Gzip)
                    && matches!(error, SourceServiceError::RetainedBytes { .. })
                    && self.reports_qualification_graph()
                {
                    state.retained_reservation_site = Some((
                        RetainedSourceReservationSite::GzipDecoder,
                        std::panic::Location::caller(),
                    ));
                }
                let first =
                    Self::poison_locked(&mut state, error, SourceTimeoutOrigin::unattributed());
                drop(state);
                self.cancelled.send_replace(true);
                return Err(first);
            }
        };
        state.counters.live_decoder_bytes = next;
        state.counters.peak_decoder_bytes = state.counters.peak_decoder_bytes.max(next);
        Ok(SourceDecoderReservation {
            scope: Arc::clone(self),
            bytes,
            #[cfg(all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            ))]
            _command_credit: command_credit,
        })
    }
}

/// A non-cloneable credit retires only when its sole decoder owner drops it.
pub(in crate::runtime) struct SourceDecoderReservation {
    scope: Arc<SourceServiceScope>,
    bytes: usize,
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    _command_credit: Option<crate::runtime::repository_physical_root::ResourceCredit>,
}

impl Drop for SourceDecoderReservation {
    fn drop(&mut self) {
        let mut state = self.scope.state();
        state.counters.live_decoder_bytes -= self.bytes;
    }
}

#[cfg(test)]
#[path = "decoder_reservation_tests.rs"]
mod tests;
