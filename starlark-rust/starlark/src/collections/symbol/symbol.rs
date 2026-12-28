/*
 * Copyright 2019 The Starlark in Rust Authors.
 * Copyright (c) Facebook, Inc. and its affiliates.
 *
 * Licensed under the Apache License, Version 2.0 (the "License");
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 *
 *     https://www.apache.org/licenses/LICENSE-2.0
 *
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 */

use std::fmt;
use std::fmt::Debug;
use std::mem;
use std::slice;
use std::str;

use allocative::Allocative;
use starlark_derive::Trace;
use starlark_map::Hashed;
use starlark_map::StarlarkHashValue;
use triomphe::ThinArc;

use crate as starlark;
use crate::coerce::Coerce;
use crate::collections::aligned_padded_str::AlignedPaddedStr;

/// Immutable metadata shared with the padded string words by every symbol clone.
#[derive(Trace, Allocative)]
struct SymbolHeader {
    len: u32,
    small_hash: StarlarkHashValue,
}

/// A pre-hashed string used for efficient dictionary lookup.
#[derive(Clone, Trace, Allocative)]
pub(crate) struct Symbol {
    payload: ThinArc<SymbolHeader, usize>,
}

unsafe impl Coerce<Symbol> for Symbol {}

impl Debug for Symbol {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.as_str().fmt(f)
    }
}

impl PartialEq for Symbol {
    fn eq(&self, other: &Self) -> bool {
        if self.payload.header.header.len != other.payload.header.header.len {
            return false;
        }

        let p1 = &self.payload.slice;
        let p2 = &other.payload.slice;
        // Important to use the payload len, which is in u64 units, rather than len which is in u8
        for i in 0..self.payload.slice.len() {
            // Safe because we checked the lengths at the start
            if unsafe { p1.get_unchecked(i) != p2.get_unchecked(i) } {
                return false;
            }
        }
        true
    }
}

impl Eq for Symbol {}

impl Symbol {
    pub(crate) fn new(x: &str) -> Self {
        Self::new_hashed(Hashed::new(x))
    }

    pub(crate) fn new_hashed(x: Hashed<&str>) -> Self {
        let payload = ThinArc::from_header_and_iter(
            SymbolHeader {
                len: x.key().len().try_into().unwrap(),
                small_hash: x.hash(),
            },
            x.key()
                .as_bytes()
                .chunks(mem::size_of::<usize>())
                .map(|chunk| {
                    let mut word = [0; mem::size_of::<usize>()];
                    word[..chunk.len()].copy_from_slice(chunk);
                    usize::from_ne_bytes(word)
                }),
        );
        Self { payload }
    }

    #[inline]
    pub(crate) fn hash(&self) -> u64 {
        self.small_hash().promote()
    }

    pub(crate) fn as_str(&self) -> &str {
        // All safe because we promise we started out with a str
        unsafe {
            let s = slice::from_raw_parts(
                self.payload.slice.as_ptr() as *const u8,
                self.payload.header.header.len as usize,
            );
            str::from_utf8_unchecked(s)
        }
    }

    #[inline]
    pub(crate) fn as_aligned_padded_str(&self) -> AlignedPaddedStr<'_> {
        unsafe {
            AlignedPaddedStr::new(
                self.payload.header.header.len as usize,
                self.payload.slice.as_ptr(),
            )
        }
    }

    pub(crate) fn as_str_hashed(&self) -> Hashed<&str> {
        Hashed::new_unchecked(self.small_hash(), self.as_str())
    }

    pub(crate) fn small_hash(&self) -> StarlarkHashValue {
        self.payload.header.header.small_hash
    }
}
