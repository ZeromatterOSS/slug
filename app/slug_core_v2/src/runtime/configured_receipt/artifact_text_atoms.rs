//! Exact, bounded text atoms for the artifact definition wire.
use sha2::Digest;
use sha2::Sha256;
use slug_query_v2::receipt::GraphReceiptError;
use slug_query_v2::receipt::GraphReceiptLimit;

// 00 = literal length, 01 = literal length and define the next ordinal,
// 10 = previously defined ordinal, all ones = absent. Field positions remain
// typed by their enclosing frame. Length zero is an explicit empty string.
const DEFINE: u32 = 1 << 30;
const REFERENCE: u32 = 1 << 31;
const ABSENT: u32 = u32::MAX;
const BUCKETS: usize = 1_024;
const WAYS: usize = 8;
const ORDINARY_SLOTS: usize = BUCKETS * WAYS / 2;
const MAX_ATOM_BYTES: usize = 512;
const ATOM_WORK: usize = 32 << 20;

#[derive(Clone, Copy)]
struct Atom<'a> {
    value: &'a str,
    hash: u32,
    ordinal: u32,
}

type Bucket<'a> = [Option<Atom<'a>>; WAYS];

pub(super) struct TextAtoms<'a> {
    buckets: Vec<Bucket<'a>>,
    next: u32,
    ordinary_remaining: usize,
    work: usize,
}

pub(super) struct TextFrame<'a, const N: usize> {
    pub(super) words: [[u8; 4]; N],
    pub(super) payload: [&'a [u8]; N],
}

fn spend(work: &mut usize, amount: usize) -> bool {
    let Some(remaining) = work.checked_sub(amount) else {
        return false;
    };
    *work = remaining;
    true
}

impl<'a> TextAtoms<'a> {
    pub(super) fn new(available_bytes: usize) -> Self {
        let mut buckets = Vec::new();
        if BUCKETS * std::mem::size_of::<Bucket<'a>>() <= available_bytes
            && buckets.try_reserve_exact(BUCKETS).is_ok()
        {
            buckets.resize(BUCKETS, [None; WAYS]);
        }
        Self {
            buckets,
            next: 0,
            ordinary_remaining: ORDINARY_SLOTS,
            work: ATOM_WORK,
        }
    }

    pub(super) fn frame<const N: usize>(
        &mut self,
        parts: [Option<&'a str>; N],
        prefer: [bool; N],
    ) -> Result<TextFrame<'a, N>, GraphReceiptError> {
        let prior_scalar = self.next;
        let mut words = [[0; 4]; N];
        let mut payload: [&[u8]; N] = [&[]; N];
        for (slot, part) in parts.into_iter().enumerate() {
            let (code, body) = match part {
                None => (ABSENT, &[][..]),
                Some(text) => self.atom(text, prefer[slot], prior_scalar)?,
            };
            words[slot] = code.to_be_bytes();
            payload[slot] = body;
        }
        Ok(TextFrame { words, payload })
    }

    fn atom(
        &mut self,
        text: &'a str,
        prefer: bool,
        prior_scalar: u32,
    ) -> Result<(u32, &'a [u8]), GraphReceiptError> {
        let length = u32::try_from(text.len())
            .ok()
            .filter(|&n| n < DEFINE)
            .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Bytes))?;
        let literal = (length, text.as_bytes());
        if self.buckets.is_empty()
            || !(4..=MAX_ATOM_BYTES).contains(&text.len())
            || !spend(&mut self.work, text.len() + 1)
        {
            return Ok(literal);
        }
        // The routing hash influences which literals are interned. Use an
        // endian-independent hash so the same text stream chooses the same wire.
        let digest = Sha256::digest(text.as_bytes());
        let hash = u32::from_be_bytes(digest[..4].try_into().expect("hash prefix"));
        let bucket = &mut self.buckets[hash as usize % BUCKETS];
        // No deletions or relocation. At most WAYS independently guarded
        // comparisons, and only exact text equality can issue a reference.
        for slot in bucket {
            if !spend(&mut self.work, 1) {
                break;
            }
            let Some(stored) = slot else {
                if !prefer && self.ordinary_remaining == 0 {
                    break;
                }
                if !prefer {
                    self.ordinary_remaining -= 1;
                }
                *slot = Some(Atom {
                    value: text,
                    hash,
                    ordinal: self.next,
                });
                self.next += 1;
                return Ok((length | DEFINE, text.as_bytes()));
            };
            if stored.hash == hash && stored.value.len() == text.len() {
                // Identical text must spend the same budget even if one
                // producer shares its allocation and the other copies it.
                if !spend(&mut self.work, text.len()) {
                    break;
                }
                if stored.value == text {
                    return Ok(if stored.ordinal < prior_scalar {
                        (REFERENCE | stored.ordinal, &[])
                    } else {
                        literal
                    });
                }
            }
        }
        Ok(literal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode<'a, const N: usize>(
        words: [[u8; 4]; N],
        mut bytes: &'a [u8],
        table: &mut Vec<&'a str>,
    ) -> Option<[Option<&'a str>; N]> {
        let mut fields = [None; N];
        for (field, code) in fields.iter_mut().zip(words.map(u32::from_be_bytes)) {
            if code == ABSENT {
                continue;
            }
            if code & REFERENCE != 0 {
                if code & DEFINE != 0 {
                    return None;
                }
                *field = Some(*table.get((code & !REFERENCE) as usize)?);
                continue;
            }
            let (text, tail) = bytes.split_at_checked((code & !DEFINE) as usize)?;
            let text = std::str::from_utf8(text).ok()?;
            bytes = tail;
            if code & DEFINE != 0 {
                table.push(text);
            }
            *field = Some(text);
        }
        bytes.is_empty().then_some(fields)
    }

    #[test]
    fn artifact_text_atoms_decode_definitions_and_exact_references() {
        let mut atoms = TextAtoms::new(usize::MAX);
        let first = "external_repository";
        let independently_allocated = first.to_owned();
        let mapping = "ordered_mapping";
        let first_frame = atoms
            .frame(
                [Some(first), Some(""), None, Some(mapping), Some(first)],
                [true; 5],
            )
            .unwrap();
        let next_frame = atoms
            .frame(
                [
                    Some(mapping),
                    Some(independently_allocated.as_str()),
                    Some("some-file"),
                ],
                [true; 3],
            )
            .unwrap();
        let first_body = first_frame.payload.concat();
        let next_body = next_frame.payload.concat();
        assert_eq!(next_body, b"some-file");
        assert_eq!(u32::from_be_bytes(first_frame.words[4]), first.len() as u32);

        let mut table = Vec::new();
        assert!(decode(next_frame.words, &next_body, &mut table).is_none());
        assert_eq!(
            decode(first_frame.words, &first_body, &mut table),
            Some([Some(first), Some(""), None, Some(mapping), Some(first)]),
        );
        assert_eq!(
            decode(next_frame.words, &next_body, &mut table),
            Some([Some(mapping), Some(first), Some("some-file")]),
        );
        assert_eq!(table, [first, mapping, "some-file"]);
    }

    #[test]
    fn artifact_text_atoms_keep_literal_fallback_when_work_or_slots_end() {
        let exact = "verified-existing";
        let fresh = "different-new-text";
        let independent = exact.to_owned();
        let mut atoms = TextAtoms::new(usize::MAX);
        fn encode<'a>(atoms: &mut TextAtoms<'a>, text: &'a str, prefer: bool) -> (u32, &'a [u8]) {
            atoms.atom(text, prefer, atoms.next).unwrap()
        }
        let literal = |text: &str| text.len() as u32;
        assert_ne!(encode(&mut atoms, exact, false).0 & DEFINE, 0);
        atoms.ordinary_remaining = 0;
        assert_eq!(encode(&mut atoms, exact, false), (REFERENCE, &[][..]));
        assert_eq!(
            encode(&mut atoms, fresh, false),
            (literal(fresh), fresh.as_bytes())
        );
        assert_ne!(encode(&mut atoms, fresh, true).0 & DEFINE, 0);
        // Enough for hashing and one slot, but not for exact text comparison.
        for text in [exact, independent.as_str()] {
            atoms.work = text.len() + 2;
            assert_eq!(
                encode(&mut atoms, text, true),
                (literal(text), text.as_bytes())
            );
        }
        assert_eq!(
            encode(&mut TextAtoms::new(0), exact, true),
            (literal(exact), exact.as_bytes())
        );
    }
}
