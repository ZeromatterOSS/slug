//! Preserve the numerical word sequence while sharing immutable pages.

use std::cell::Cell;
use std::mem::size_of;

use super::shared_slices::SharedSlices;
use super::*;

const PAGE_WORDS: usize = 16;
const RANK_BITS: usize = 16;
const PAGES_PER_MASK: usize = u64::BITS as usize - RANK_BITS;

pub(super) struct EdgeSharingWork(Cell<usize>);

impl EdgeSharingWork {
    pub(super) fn new(remaining: usize) -> Self {
        Self(Cell::new(remaining))
    }

    pub(super) fn remaining(&self) -> usize {
        self.0.get()
    }

    pub(super) fn pay(&self, visits: usize) -> Option<()> {
        self.0.set(self.remaining().checked_sub(visits)?);
        Some(())
    }

    pub(super) fn equal(&self, left: &[u64], right: &[u64]) -> bool {
        std::ptr::eq(left, right)
            || (left.len() == right.len()
                && left
                    .iter()
                    .zip(right)
                    .all(|(a, b)| self.pay(1).is_some() && a == b))
    }
}

#[derive(Debug, Allocative)]
pub(super) struct EdgePages {
    len: usize,
    private: Box<[u64]>,
    pages: Box<[Arc<[u64]>]>,
    masks: Box<[u64]>,
}

impl EdgePages {
    pub(super) fn eligible(words: usize) -> bool {
        words >= 2 * PAGE_WORDS
    }

    pub(super) fn page_count(words: usize) -> usize {
        words.div_ceil(PAGE_WORDS)
    }

    pub(super) fn record_overhead(words: usize) -> usize {
        let pages = Self::page_count(words);
        1 + pages + pages.div_ceil(PAGES_PER_MASK)
    }

    pub(super) fn allocation_forecast(words: usize) -> usize {
        let pages = Self::page_count(words);
        size_of::<Self>()
            + 2 * size_of::<usize>()
            + Self::word_bytes(words)
            + pages * (2 * size_of::<usize>() + 2 * size_of::<Arc<[u64]>>())
            + Self::word_bytes(pages.div_ceil(PAGES_PER_MASK))
    }

    pub(super) fn pack(
        words: &[u64],
        storage: &SharedSlices<u64>,
        work: &EdgeSharingWork,
    ) -> Option<Self> {
        let page_count = Self::page_count(words.len());
        assert!(page_count <= u16::MAX as usize);
        let mut masks = vec![0; page_count.div_ceil(PAGES_PER_MASK)];
        let mut shared = Vec::with_capacity(page_count);
        let mut private_words = 0;
        for (index, words) in words.chunks(PAGE_WORDS).enumerate() {
            work.pay(1)?;
            let within = index % PAGES_PER_MASK;
            let mask = &mut masks[index / PAGES_PER_MASK];
            if within == 0 {
                *mask = (shared.len() as u64) << PAGES_PER_MASK;
            }
            let page = (words.len() >= 4)
                .then(|| {
                    work.pay(words.len())?;
                    storage.try_share(
                        fxhash::hash64(words),
                        Self::word_bytes(words.len()) + 2 * size_of::<usize>(),
                        |prior| work.equal(prior, words),
                        || {
                            work.pay(words.len())?;
                            Some(Arc::from(words))
                        },
                    )
                })
                .flatten();
            if let Some(page) = page {
                *mask |= 1 << within;
                shared.push(page);
            } else {
                private_words += words.len();
            }
        }
        if shared.is_empty() {
            return None;
        }
        work.pay(page_count + private_words)?;
        let mut private = Vec::with_capacity(private_words);
        for (index, words) in words.chunks(PAGE_WORDS).enumerate() {
            let mask = masks[index / PAGES_PER_MASK];
            if mask & (1 << (index % PAGES_PER_MASK)) == 0 {
                private.extend_from_slice(words);
            }
        }
        Some(Self {
            len: words.len(),
            private: private.into_boxed_slice(),
            pages: shared.into_boxed_slice(),
            masks: masks.into_boxed_slice(),
        })
    }

    pub(super) fn len(&self) -> usize {
        self.len
    }

    pub(super) fn word(&self, index: usize) -> u64 {
        let page = index / PAGE_WORDS;
        let offset = index % PAGE_WORDS;
        let mask = self.masks[page / PAGES_PER_MASK];
        let bit = 1 << (page % PAGES_PER_MASK);
        let rank = (mask >> PAGES_PER_MASK) as usize + (mask & (bit - 1)).count_ones() as usize;
        if mask & bit != 0 {
            self.pages[rank][offset]
        } else {
            self.private[(page - rank) * PAGE_WORDS + offset]
        }
    }

    pub(super) fn matches(&self, words: &[u64], work: &EdgeSharingWork) -> bool {
        self.len == words.len()
            && words
                .iter()
                .enumerate()
                .all(|(index, &word)| work.pay(1).is_some() && self.word(index) == word)
    }

    pub(super) fn directory_records(&self) -> usize {
        1 + self.private.len() + self.masks.len() + self.pages.len()
    }

    pub(super) fn directory_bytes(&self) -> usize {
        size_of::<Self>()
            + 2 * size_of::<usize>()
            + size_of_val(self.pages.as_ref())
            + size_of_val(self.private.as_ref())
            + size_of_val(self.masks.as_ref())
    }

    pub(super) fn records(&self) -> usize {
        self.directory_records() + self.len - self.private.len()
    }

    pub(super) fn bytes(&self) -> usize {
        self.directory_bytes()
            + Self::word_bytes(self.len - self.private.len())
            + 2 * size_of::<usize>() * self.pages.len()
    }

    pub(super) fn page_backings(&self) -> impl Iterator<Item = (usize, usize, usize)> + '_ {
        self.pages.iter().map(|page| {
            (
                page.as_ptr() as usize,
                page.len(),
                Self::word_bytes(page.len()) + 2 * size_of::<usize>(),
            )
        })
    }

    fn word_bytes(words: usize) -> usize {
        words * size_of::<u64>()
    }
}

#[cfg(test)]
#[test]
fn shared_pages_and_private_words_cross_directory_and_tail_boundaries() {
    let storage = SharedSlices::new(1024);
    let len = (PAGES_PER_MASK + 4) * PAGE_WORDS + 3;
    let words: Vec<_> = (0..len)
        .map(|index| {
            if index / PAGE_WORDS % 3 == 0 {
                u64::MAX
            } else {
                index as u64
            }
        })
        .collect();
    let work = EdgeSharingWork::new(100_000);
    let pages = EdgePages::pack(&words, &storage, &work).unwrap();
    assert_eq!(pages.masks.len(), 2);
    assert!(!pages.pages.is_empty() && pages.private.len() > 3);
    assert!(pages.matches(&words, &work));
}
