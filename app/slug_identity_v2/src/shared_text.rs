//! One immutable allocation for a label's text and optional scope metadata.
use std::alloc::Layout;
use std::cmp::Ordering;
use std::fmt;
use std::hash::Hash;
use std::hash::Hasher;

use allocative::Allocative;
use triomphe::HeaderWithLength;
use triomphe::ThinArc;

#[derive(Allocative)]
pub(crate) struct SharedText<H = ()>(ThinArc<H, u8>);

impl<H> Clone for SharedText<H> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<H> SharedText<H> {
    pub(crate) fn new(header: H, text: &str) -> Self {
        Self(ThinArc::from_header_and_slice(header, text.as_bytes()))
    }

    pub(crate) fn as_str(&self) -> &str {
        // SAFETY: construction copies valid UTF-8 into an immutable slice.
        unsafe { std::str::from_utf8_unchecked(&self.0.slice) }
    }

    pub(crate) fn header(&self) -> &H {
        &self.0.header.header
    }

    pub(crate) fn allocation_bytes(len: usize) -> usize {
        // ThinArc stores one reference count and the header with inline length.
        let header = Layout::new::<usize>()
            .extend(Layout::new::<HeaderWithLength<H>>())
            .expect("label text header fits")
            .0;
        (header.size() + len).next_multiple_of(header.align())
    }

    pub(crate) fn retained_capacity_bytes(&self) -> usize {
        Self::allocation_bytes(self.0.slice.len())
    }
}

impl fmt::Debug for SharedText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

impl PartialEq for SharedText {
    fn eq(&self, other: &Self) -> bool {
        self.0.as_ptr() == other.0.as_ptr() || self.as_str() == other.as_str()
    }
}

impl Eq for SharedText {}

impl PartialOrd for SharedText {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for SharedText {
    fn cmp(&self, other: &Self) -> Ordering {
        self.as_str().cmp(other.as_str())
    }
}

impl Hash for SharedText {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_str().hash(state);
    }
}
