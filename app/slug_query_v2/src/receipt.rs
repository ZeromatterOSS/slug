//! Typed, streaming bytes for command comparison receipts.
//!
//! A receipt is diagnostic evidence. Its digest carries no graph, cache, or
//! execution authority. Each section has its own explicit budget.

use std::fmt;
use std::fmt::Write as _;

use allocative::Allocative;
use sha2::Digest;
use sha2::Sha256;

const DOMAIN: &[u8] = b"slug.graph-receipt\0";
pub const GRAPH_RECEIPT_VERSION: u16 = 1;
const SECTION_NAME_LIMIT: usize = 48;

#[derive(Debug, Clone, Copy, Eq, PartialEq, Allocative)]
#[repr(u8)]
pub enum GraphReceiptVerb {
    Query = 1,
    Cquery = 2,
    Aquery = 3,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Allocative)]
pub struct GraphReceiptLimits {
    rows: usize,
    visits: usize,
    encoded_bytes: usize,
    depth: usize,
}

impl GraphReceiptLimits {
    pub const fn new(rows: usize, visits: usize, encoded_bytes: usize, depth: usize) -> Self {
        Self {
            rows,
            visits,
            encoded_bytes,
            depth,
        }
    }
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Allocative)]
pub enum GraphReceiptLimit {
    Rows,
    Visits,
    Bytes,
    Depth,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Allocative)]
pub enum GraphReceiptError {
    InvalidSection,
    FieldOrder,
    SequenceLength,
    Limit(GraphReceiptLimit),
    Unsupported(&'static str),
}

impl fmt::Display for GraphReceiptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSection => f.write_str("invalid graph receipt section"),
            Self::FieldOrder => f.write_str("graph receipt fields must have increasing tags"),
            Self::SequenceLength => f.write_str("graph receipt sequence length differs"),
            Self::Limit(limit) => write!(f, "graph receipt limit exceeded ({limit:?})"),
            Self::Unsupported(reason) => write!(f, "unsupported graph receipt field ({reason})"),
        }
    }
}

impl std::error::Error for GraphReceiptError {}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Allocative)]
pub struct GraphReceiptDigest {
    pub rows: usize,
    pub visits: usize,
    pub encoded_bytes: usize,
    pub sha256: [u8; 32],
}

impl GraphReceiptDigest {
    /// One bounded terminal record of a completed receipt section.
    pub fn terminal_json(
        &self,
        verb: GraphReceiptVerb,
        section: &'static str,
    ) -> Result<String, GraphReceiptError> {
        validate_section(section)?;
        let verb = match verb {
            GraphReceiptVerb::Query => "query",
            GraphReceiptVerb::Cquery => "cquery",
            GraphReceiptVerb::Aquery => "aquery",
        };
        let mut output = format!(
            r#"{{"slug_graph_receipt":{{"version":{},"verb":"{verb}","section":"{section}","rows":{},"visits":{},"encoded_bytes":{},"sha256":""#,
            GRAPH_RECEIPT_VERSION, self.rows, self.visits, self.encoded_bytes,
        );
        for byte in self.sha256 {
            write!(output, "{byte:02x}").unwrap();
        }
        output.push_str("\"}}\n");
        Ok(output)
    }
}

#[test]
fn terminal_receipt_is_one_bounded_versioned_json_record() {
    let digest = GraphReceiptDigest {
        rows: 1,
        visits: 2,
        encoded_bytes: 3,
        sha256: [0xab; 32],
    };
    let json = digest
        .terminal_json(GraphReceiptVerb::Query, "loading_query_edges")
        .unwrap();
    assert_eq!(
        json,
        concat!(
            r#"{"slug_graph_receipt":{"version":1,"verb":"query","section":"loading_query_edges","rows":1,"visits":2,"encoded_bytes":3,"sha256":""#,
            "abababababababababababababababababababababababababababababababab",
            "\"}}\n",
        )
    );
    assert_eq!(
        digest.terminal_json(GraphReceiptVerb::Query, "invalid\"section"),
        Err(GraphReceiptError::InvalidSection),
    );
}

fn validate_section(section: &str) -> Result<(), GraphReceiptError> {
    if section.is_empty()
        || section.len() > SECTION_NAME_LIMIT
        || !section.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_' | b'.')
        })
    {
        return Err(GraphReceiptError::InvalidSection);
    }
    Ok(())
}

// Wire tags are explicit and versioned. Each value is self-delimiting: records
// end with a marker. Sequences carry their exact count before or after their values.
#[repr(u8)]
enum Wire {
    Record = 1,
    Field = 2,
    EndRecord = 3,
    Sequence = 4,
    Bytes = 5,
    Text = 6,
    U32 = 7,
    U64 = 8,
    Bool = 9,
    Absent = 10,
    Present = 11,
    EndSection = 12,
    StreamSequence = 13,
    EndStreamSequence = 14,
    Supplement = 15,
}

const SECTION_TRAILER_BYTES: usize = 1 + std::mem::size_of::<u64>();

pub struct GraphReceiptWriter {
    hash: Sha256,
    limits: GraphReceiptLimits,
    rows: usize,
    visits: usize,
    encoded_bytes: usize,
    failure: Option<GraphReceiptError>,
}

impl GraphReceiptWriter {
    pub fn new(
        verb: GraphReceiptVerb,
        section: &'static str,
        limits: GraphReceiptLimits,
    ) -> Result<Self, GraphReceiptError> {
        validate_section(section)?;
        let mut writer = Self {
            hash: Sha256::new(),
            limits,
            rows: 0,
            visits: 0,
            encoded_bytes: 0,
            failure: None,
        };
        writer.write(&[
            DOMAIN,
            &GRAPH_RECEIPT_VERSION.to_be_bytes(),
            &[verb as u8, section.len() as u8],
            section.as_bytes(),
        ])?;
        Ok(writer)
    }

    /// Write a top-level row. Nested records consume visits but no row slots.
    pub fn record(
        &mut self,
        tag: u16,
        fields: impl FnOnce(&mut GraphReceiptRecord<'_>) -> Result<(), GraphReceiptError>,
    ) -> Result<(), GraphReceiptError> {
        self.check()?;
        let next = self.rows.checked_add(1).filter(|&n| n <= self.limits.rows);
        let Some(next) = next else {
            return self.refuse(GraphReceiptError::Limit(GraphReceiptLimit::Rows));
        };
        let depth = self.child_depth(0)?;
        self.write_record(tag, depth, fields)?;
        self.rows = next;
        Ok(())
    }

    /// Accepted writer visits and the fixed section limit, including after refusal.
    pub fn visit_usage(&self) -> (usize, usize) {
        (self.visits, self.limits.visits)
    }

    pub fn row_usage(&self) -> (usize, usize) {
        (self.rows, self.limits.rows)
    }

    pub fn encoded_byte_usage(&self) -> (usize, usize) {
        (self.encoded_bytes, self.limits.encoded_bytes)
    }

    /// Account for the section trailer without changing the hash.
    pub fn finished_usage(&self) -> Result<(usize, usize), GraphReceiptError> {
        self.check()?;
        let bytes = self.encoded_bytes
            .checked_add(SECTION_TRAILER_BYTES)
            .filter(|&bytes| bytes <= self.limits.encoded_bytes)
            .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Bytes))?;
        Ok((self.visits, bytes))
    }

    /// Write one optional row if it fits the live section and caller's budget.
    /// Only the fixed-size hash state and counters are copied. The caller
    /// stops the optional sequence on a limit without retrying the row.
    pub fn try_record_within(
        &mut self,
        tag: u16,
        remaining: (usize, usize),
        fields: impl FnOnce(&mut GraphReceiptRecord<'_>) -> Result<(), GraphReceiptError>,
    ) -> Result<Result<(), GraphReceiptLimit>, GraphReceiptError> {
        let mut trial = self.optional_trial(remaining)?;
        match trial.record(tag, fields) {
            Ok(()) => {
                trial.limits = self.limits;
                *self = trial;
                Ok(Ok(()))
            }
            Err(GraphReceiptError::Limit(limit)) => Ok(Err(limit)),
            Err(error) => Err(error),
        }
    }

    /// Finish with one optional typed supplement to existing rows. A refused
    /// supplement changes neither the base digest nor the action row count.
    pub fn finish_with_optional_supplement(
        mut self,
        tag: u16,
        mut remaining: (usize, usize),
        fields: impl FnOnce(&mut GraphReceiptRecord<'_>) -> Result<(), GraphReceiptError>,
    ) -> Result<(GraphReceiptDigest, Result<(), GraphReceiptError>), GraphReceiptError> {
        let outcome = self.try_supplement_within(tag, &mut remaining, fields)?;
        Ok((self.finish()?, outcome))
    }

    /// Attempt one typed supplement without finalizing ordinary rows. The
    /// shared optional allowance pays visits and bytes even on refusal.
    /// External shape work and ordinal tables belong to the caller.
    pub fn try_supplement_within(
        &mut self,
        tag: u16,
        remaining: &mut (usize, usize),
        fields: impl FnOnce(&mut GraphReceiptRecord<'_>) -> Result<(), GraphReceiptError>,
    ) -> Result<Result<(), GraphReceiptError>, GraphReceiptError> {
        let mut trial = self.optional_trial(*remaining)?;
        let outcome = (|| {
            trial.visit()?;
            trial.write(&[&[Wire::Supplement as u8]])?;
            let depth = trial.child_depth(0)?;
            trial.write_record(tag, depth, fields)
        })();
        *remaining = (
            remaining.0 - (trial.visits - self.visits),
            remaining.1 - (trial.encoded_bytes - self.encoded_bytes),
        );
        if outcome.is_ok() {
            trial.limits = self.limits;
            *self = trial;
        }
        Ok(outcome)
    }

    fn optional_trial(&self, remaining: (usize, usize)) -> Result<Self, GraphReceiptError> {
        self.finished_usage()?;
        Ok(Self {
            hash: self.hash.clone(),
            limits: GraphReceiptLimits {
                visits: self.limits.visits.min(self.visits.saturating_add(remaining.0)),
                encoded_bytes: (self.limits.encoded_bytes - SECTION_TRAILER_BYTES)
                    .min(self.encoded_bytes.saturating_add(remaining.1)),
                ..self.limits
            },
            rows: self.rows,
            visits: self.visits,
            encoded_bytes: self.encoded_bytes,
            failure: None,
        })
    }

    /// Digest the current prefix as a complete section without changing its
    /// hash, counters, or remaining receipt allowances.
    pub fn current_digest(&self) -> Result<GraphReceiptDigest, GraphReceiptError> {
        let (visits, encoded_bytes) = self.finished_usage()?;
        let mut hash = self.hash.clone();
        hash.update([Wire::EndSection as u8]);
        hash.update(count_bytes(self.rows));
        Ok(GraphReceiptDigest {
            rows: self.rows,
            visits,
            encoded_bytes,
            sha256: hash.finalize().into(),
        })
    }

    pub fn finish(mut self) -> Result<GraphReceiptDigest, GraphReceiptError> {
        let rows = count_bytes(self.rows);
        self.write(&[&[Wire::EndSection as u8], &rows])?;
        Ok(GraphReceiptDigest {
            rows: self.rows,
            visits: self.visits,
            encoded_bytes: self.encoded_bytes,
            sha256: self.hash.finalize().into(),
        })
    }

    fn check(&self) -> Result<(), GraphReceiptError> {
        self.failure.map_or(Ok(()), Err)
    }

    fn refuse<T>(&mut self, error: GraphReceiptError) -> Result<T, GraphReceiptError> {
        Err(*self.failure.get_or_insert(error))
    }

    fn check_result<T>(
        &mut self,
        result: Result<T, GraphReceiptError>,
    ) -> Result<T, GraphReceiptError> {
        self.check()?;
        match result {
            Ok(value) => Ok(value),
            Err(error) => self.refuse(error),
        }
    }

    fn child_depth(&mut self, depth: usize) -> Result<usize, GraphReceiptError> {
        self.check()?;
        match depth.checked_add(1).filter(|&n| n <= self.limits.depth) {
            Some(next) => Ok(next),
            None => self.refuse(GraphReceiptError::Limit(GraphReceiptLimit::Depth)),
        }
    }

    fn visit(&mut self) -> Result<(), GraphReceiptError> {
        self.check()?;
        match self
            .visits
            .checked_add(1)
            .filter(|&n| n <= self.limits.visits)
        {
            Some(next) => {
                self.visits = next;
                Ok(())
            }
            None => self.refuse(GraphReceiptError::Limit(GraphReceiptLimit::Visits)),
        }
    }

    fn write(&mut self, pieces: &[&[u8]]) -> Result<(), GraphReceiptError> {
        self.check()?;
        let next = pieces
            .iter()
            .try_fold(self.encoded_bytes, |bytes, piece| {
                bytes.checked_add(piece.len())
            })
            .filter(|&bytes| bytes <= self.limits.encoded_bytes);
        let Some(next) = next else {
            return self.refuse(GraphReceiptError::Limit(GraphReceiptLimit::Bytes));
        };
        self.encoded_bytes = next;
        for piece in pieces {
            self.hash.update(piece);
        }
        Ok(())
    }

    fn write_record(
        &mut self,
        tag: u16,
        depth: usize,
        fields: impl FnOnce(&mut GraphReceiptRecord<'_>) -> Result<(), GraphReceiptError>,
    ) -> Result<(), GraphReceiptError> {
        self.visit()?;
        self.write(&[&[Wire::Record as u8], &tag.to_be_bytes()])?;
        let result = fields(&mut GraphReceiptRecord {
            writer: self,
            last_field: None,
            depth,
        });
        self.check_result(result)?;
        self.write(&[&[Wire::EndRecord as u8]])
    }
}

pub struct GraphReceiptRecord<'a> {
    writer: &'a mut GraphReceiptWriter,
    last_field: Option<u16>,
    depth: usize,
}

impl GraphReceiptRecord<'_> {
    /// Work still available to the current record, including any optional trial limit.
    #[doc(hidden)]
    pub fn remaining_visits(&self) -> usize {
        self.writer.limits.visits - self.writer.visits
    }

    /// Account for bounded structural work performed while this record is live.
    #[doc(hidden)]
    pub fn charge_shape_visits(&mut self, work: usize) -> Result<(), GraphReceiptError> {
        self.writer.check()?;
        if work > self.remaining_visits() {
            return self.writer.refuse(GraphReceiptError::Limit(GraphReceiptLimit::Visits));
        }
        self.writer.visits += work;
        Ok(())
    }

    /// Check room for a final bytes field and this record's ending in an
    /// optional trial. The caller separately debits any extra preparation work.
    pub fn can_end_with_bytes_field(&self, bytes: usize, work_visits: usize) -> bool {
        // Field tag + typed bytes tag/length + final EndRecord.
        const FRAMING: usize = 3 + 1 + size_of::<u64>() + 1;
        let (visits, visit_limit) = self.writer.visit_usage();
        let (used_bytes, byte_limit) = self.writer.encoded_byte_usage();
        self.writer.failure.is_none()
            && work_visits.saturating_add(2) <= visit_limit - visits
            && bytes.saturating_add(FRAMING) <= byte_limit - used_bytes
    }

    pub fn field(
        &mut self,
        tag: u16,
        value: impl FnOnce(GraphReceiptValue<'_>) -> Result<WrittenGraphValue, GraphReceiptError>,
    ) -> Result<(), GraphReceiptError> {
        self.writer.check()?;
        if self.last_field.is_some_and(|previous| previous >= tag) {
            return self.writer.refuse(GraphReceiptError::FieldOrder);
        }
        self.last_field = Some(tag);
        self.writer.visit()?;
        self.writer
            .write(&[&[Wire::Field as u8], &tag.to_be_bytes()])?;
        let result = value(GraphReceiptValue {
            writer: &mut *self.writer,
            depth: self.depth,
        });
        self.writer.check_result(result).map(|_| ())
    }
}

pub struct GraphReceiptSequence<'a> {
    writer: &'a mut GraphReceiptWriter,
    limit: usize,
    excess: GraphReceiptError,
    written: usize,
    depth: usize,
}

impl GraphReceiptSequence<'_> {
    pub fn item(
        &mut self,
        value: impl FnOnce(GraphReceiptValue<'_>) -> Result<WrittenGraphValue, GraphReceiptError>,
    ) -> Result<(), GraphReceiptError> {
        self.writer.check()?;
        if self.written == self.limit {
            return self.writer.refuse(self.excess);
        }
        let result = value(GraphReceiptValue {
            writer: &mut *self.writer,
            depth: self.depth,
        });
        self.writer.check_result(result)?;
        self.written += 1;
        Ok(())
    }
}

pub struct GraphReceiptValue<'a> {
    writer: &'a mut GraphReceiptWriter,
    depth: usize,
}

/// Constructed only by writing one typed value in a field or sequence slot.
pub struct WrittenGraphValue(());

impl GraphReceiptValue<'_> {
    pub fn bytes(self, bytes: &[u8]) -> Result<WrittenGraphValue, GraphReceiptError> {
        self.scalar(&[&[Wire::Bytes as u8], &count_bytes(bytes.len()), bytes])
    }

    /// Write one byte value from a small, bounded set of borrowed parts.
    /// Chunk boundaries do not enter the wire representation.
    pub fn bytes_parts<const N: usize>(
        self,
        parts: [&[u8]; N],
    ) -> Result<WrittenGraphValue, GraphReceiptError> {
        const MAX_PARTS: usize = 8;
        if N > MAX_PARTS {
            return self
                .writer
                .refuse(GraphReceiptError::Unsupported("byte value part count"));
        }
        let Some(bytes) = parts
            .iter()
            .try_fold(0usize, |sum, part| sum.checked_add(part.len()))
        else {
            return self
                .writer
                .refuse(GraphReceiptError::Limit(GraphReceiptLimit::Bytes));
        };
        let tag = [Wire::Bytes as u8];
        let length = count_bytes(bytes);
        let mut framed: [&[u8]; MAX_PARTS + 2] = [&[]; MAX_PARTS + 2];
        framed[0] = &tag;
        framed[1] = &length;
        framed[2..N + 2].copy_from_slice(&parts);
        self.scalar(&framed[..N + 2])
    }

    pub fn text(self, text: &str) -> Result<WrittenGraphValue, GraphReceiptError> {
        self.scalar(&[
            &[Wire::Text as u8],
            &count_bytes(text.len()),
            text.as_bytes(),
        ])
    }

    pub fn u32(self, value: u32) -> Result<WrittenGraphValue, GraphReceiptError> {
        self.scalar(&[&[Wire::U32 as u8], &value.to_be_bytes()])
    }

    pub fn u64(self, value: u64) -> Result<WrittenGraphValue, GraphReceiptError> {
        self.scalar(&[&[Wire::U64 as u8], &value.to_be_bytes()])
    }

    pub fn boolean(self, value: bool) -> Result<WrittenGraphValue, GraphReceiptError> {
        self.scalar(&[&[Wire::Bool as u8, u8::from(value)]])
    }

    pub fn absent(self) -> Result<WrittenGraphValue, GraphReceiptError> {
        self.scalar(&[&[Wire::Absent as u8]])
    }

    pub fn present(
        self,
        value: impl FnOnce(GraphReceiptValue<'_>) -> Result<WrittenGraphValue, GraphReceiptError>,
    ) -> Result<WrittenGraphValue, GraphReceiptError> {
        let depth = self.writer.child_depth(self.depth)?;
        self.writer.visit()?;
        self.writer.write(&[&[Wire::Present as u8]])?;
        let result = value(GraphReceiptValue {
            writer: &mut *self.writer,
            depth,
        });
        self.writer.check_result(result)
    }

    pub fn record(
        self,
        tag: u16,
        fields: impl FnOnce(&mut GraphReceiptRecord<'_>) -> Result<(), GraphReceiptError>,
    ) -> Result<WrittenGraphValue, GraphReceiptError> {
        let depth = self.writer.child_depth(self.depth)?;
        self.writer.write_record(tag, depth, fields)?;
        Ok(WrittenGraphValue(()))
    }

    pub fn sequence(
        self,
        count: usize,
        items: impl FnOnce(&mut GraphReceiptSequence<'_>) -> Result<(), GraphReceiptError>,
    ) -> Result<WrittenGraphValue, GraphReceiptError> {
        let depth = self.writer.child_depth(self.depth)?;
        self.writer.visit()?;
        self.writer
            .write(&[&[Wire::Sequence as u8], &count_bytes(count)])?;
        let (result, complete) = {
            let mut sequence = GraphReceiptSequence {
                writer: &mut *self.writer,
                limit: count,
                excess: GraphReceiptError::SequenceLength,
                written: 0,
                depth,
            };
            let result = items(&mut sequence);
            (result, sequence.written == count)
        };
        self.writer.check_result(result)?;
        if !complete {
            return self.writer.refuse(GraphReceiptError::SequenceLength);
        }
        Ok(WrittenGraphValue(()))
    }

    /// Write ordered, self-delimiting values from a single bounded traversal.
    /// Each item still pays its own visits and encoded bytes. The distinct end
    /// marker and exact footer count delimit even a stream of empty values.
    pub fn streaming_sequence(
        self,
        max_items: usize,
        items: impl FnOnce(&mut GraphReceiptSequence<'_>) -> Result<(), GraphReceiptError>,
    ) -> Result<WrittenGraphValue, GraphReceiptError> {
        let depth = self.writer.child_depth(self.depth)?;
        self.writer.visit()?;
        self.writer.write(&[&[Wire::StreamSequence as u8]])?;
        let (result, count) = {
            let mut sequence = GraphReceiptSequence {
                writer: &mut *self.writer,
                limit: max_items,
                excess: GraphReceiptError::Limit(GraphReceiptLimit::Rows),
                written: 0,
                depth,
            };
            let result = items(&mut sequence);
            (result, sequence.written)
        };
        self.writer.check_result(result)?;
        self.writer
            .write(&[&[Wire::EndStreamSequence as u8], &count_bytes(count)])?;
        Ok(WrittenGraphValue(()))
    }

    fn scalar(self, pieces: &[&[u8]]) -> Result<WrittenGraphValue, GraphReceiptError> {
        self.writer.visit()?;
        self.writer.write(pieces)?;
        Ok(WrittenGraphValue(()))
    }
}

#[test]
fn current_digest_commits_the_same_prefix_without_consuming_the_writer() {
    let build = || {
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Cquery,
            "provider_identities",
            GraphReceiptLimits::new(2, 16, 256, 4),
        )
        .unwrap();
        writer.record(1, |row| row.field(1, |value| value.u32(3))).unwrap();
        writer
    };
    let mut writer = build();
    assert_eq!(writer.current_digest().unwrap(), build().finish().unwrap());
    writer.record(1, |row| row.field(1, |value| value.u32(4))).unwrap();
    assert_ne!(writer.current_digest().unwrap(), build().finish().unwrap());
}

#[test]
fn optional_record_keeps_the_sealed_prefix_on_hard_byte_limit() {
    let make = |bytes| {
        GraphReceiptWriter::new(
            GraphReceiptVerb::Cquery,
            "optional_section",
            GraphReceiptLimits::new(2, 32, bytes, 8),
        )
        .unwrap()
    };
    let mut expected = make(1024);
    expected.record(1, |row| row.field(1, |value| value.u32(7))).unwrap();
    let prefix = expected.finished_usage().unwrap();
    expected.record(2, |row| row.field(1, |value| value.text("optional"))).unwrap();
    let expected = expected.finish().unwrap();

    let mut exact = make(expected.encoded_bytes);
    exact.record(1, |row| row.field(1, |value| value.u32(7))).unwrap();
    let remaining = (expected.visits - prefix.0, expected.encoded_bytes - prefix.1);
    assert_eq!(
        exact.try_record_within(2, remaining, |row| row.field(1, |value| value.text("optional"))),
        Ok(Ok(())),
    );
    assert_eq!(exact.finish().unwrap(), expected);

    let make_prefix = || {
        let mut receipt = make(expected.encoded_bytes - 1);
        receipt.record(1, |row| row.field(1, |value| value.u32(7))).unwrap();
        receipt
    };
    let mut short = make_prefix();
    assert_eq!(
        short.try_record_within(2, remaining, |row| row.field(1, |value| value.text("optional"))),
        Ok(Err(GraphReceiptLimit::Bytes)),
    );
    assert_eq!(short.finish().unwrap(), make_prefix().finish().unwrap());
}

#[test]
fn optional_supplement_preserves_base_rows_and_exact_residual() {
    let base = || {
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Aquery, "optional_supplement_test",
            GraphReceiptLimits::new(1, 64, 2048, 16),
        ).unwrap();
        writer.record(1, |row| row.field(1, |value| value.text("ordinary"))).unwrap();
        writer
    };
    let plain = base().finish().unwrap();
    let proof = |row: &mut GraphReceiptRecord<'_>| row.field(1, |value| value.text("supplement"));
    let (complete, result) = base().finish_with_optional_supplement(1, (64, 1024), proof).unwrap();
    assert_eq!(result, Ok(()));
    assert_eq!(complete.rows, plain.rows);
    assert_ne!(complete.sha256, plain.sha256);
    let visits = complete.visits - plain.visits;
    let bytes = complete.encoded_bytes - plain.encoded_bytes;
    assert_eq!(
        base().finish_with_optional_supplement(1, (visits, bytes), proof),
        Ok((complete, Ok(()))),
    );
    for (allowance, refusal) in [
        ((visits - 1, bytes), GraphReceiptLimit::Visits),
        ((visits, bytes - 1), GraphReceiptLimit::Bytes),
    ] {
        assert_eq!(
            base().finish_with_optional_supplement(1, allowance, proof),
            Ok((plain, Err(GraphReceiptError::Limit(refusal)))),
        );
    }
    let refusal = GraphReceiptError::Unsupported("unproved optional context");
    assert_eq!(
        base().finish_with_optional_supplement(1, (visits, bytes), |row| {
            proof(row)?;
            Err(refusal)
        }),
        Ok((plain, Err(refusal))),
    );
}

#[test]
fn multiple_optional_supplements_keep_their_order_and_charge_refusals() {
    let base = || {
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Aquery,
            "supplement_order_test",
            GraphReceiptLimits::new(1, 64, 2048, 16),
        ).unwrap();
        writer.record(1, |row| row.field(1, |value| value.text("ordinary"))).unwrap();
        writer
    };
    let one = |row: &mut GraphReceiptRecord<'_>| row.field(1, |value| value.text("A"));
    let two = |row: &mut GraphReceiptRecord<'_>| row.field(1, |value| value.text("B"));
    let plain = base().finish().unwrap();
    let (single, result) = base().finish_with_optional_supplement(1, (64, 1024), one).unwrap();
    assert_eq!(result, Ok(()));
    let cost = (single.visits - plain.visits, single.encoded_bytes - plain.encoded_bytes);

    let mut normal = base();
    let mut remaining = (cost.0 * 2, cost.1 * 2);
    assert_eq!(normal.try_supplement_within(1, &mut remaining, one), Ok(Ok(())));
    assert_eq!(normal.try_supplement_within(2, &mut remaining, two), Ok(Ok(())));
    let expected = normal.finish().unwrap();
    assert_eq!(remaining, (0, 0));
    assert_eq!(expected.rows, plain.rows);

    let mut retried = base();
    let mut remaining = (cost.0 * 3, cost.1 * 3);
    let refusal = GraphReceiptError::Unsupported("unproved owner");
    assert_eq!(retried.try_supplement_within(1, &mut remaining, one), Ok(Ok(())));
    assert_eq!(retried.try_supplement_within(3, &mut remaining, |row| {
        two(row)?;
        Err(refusal)
    }), Ok(Err(refusal)));
    assert!(remaining.0 < cost.0 * 2 && remaining.1 < cost.1 * 2);
    assert_eq!(retried.try_supplement_within(2, &mut remaining, two), Ok(Ok(())));
    assert_eq!(retried.finish().unwrap(), expected);

    let mut short = base();
    let mut remaining = (cost.0 - 1, cost.1);
    assert_eq!(
        short.try_supplement_within(1, &mut remaining, one),
        Ok(Err(GraphReceiptError::Limit(GraphReceiptLimit::Visits))),
    );
    assert_eq!(short.finish().unwrap(), plain);
}

#[test]
fn optional_final_bytes_field_preserves_prefix_at_its_exact_budget() {
    let base = || {
        GraphReceiptWriter::new(
            GraphReceiptVerb::Aquery,
            "optional_suffix",
            GraphReceiptLimits::new(1, 64, 1024, 4),
        )
        .unwrap()
    };
    let write = |budget, suffix| {
        let mut writer = base();
        let mut wrote = false;
        let mut remaining = budget;
        writer
            .try_supplement_within(1, &mut remaining, |row| {
                row.field(1, |value| value.u32(0))?;
                if suffix && row.can_end_with_bytes_field(4, 7) {
                    row.field(2, |value| value.bytes(&[0; 4]))?;
                    wrote = true;
                }
                Ok(())
            })
            .unwrap()
            .unwrap();
        (writer.finish().unwrap(), wrote)
    };
    let bare = base().finish().unwrap();
    let (plain, _) = write((64, 1024), false);
    let (full, _) = write((64, 1024), true);
    let visits = full.visits - bare.visits + 7;
    let bytes = full.encoded_bytes - bare.encoded_bytes;
    assert_eq!(write((visits, bytes), true), (full, true));
    assert_eq!(write((visits - 1, bytes), true), (plain, false));
    assert_eq!(write((visits, bytes - 1), true), (plain, false));
}

fn count_bytes(count: usize) -> [u8; 8] {
    (count as u64).to_be_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: GraphReceiptLimits = GraphReceiptLimits::new(10, 100, 1024, 10);

    fn writer(limits: GraphReceiptLimits) -> GraphReceiptWriter {
        GraphReceiptWriter::new(GraphReceiptVerb::Query, "loading-edges", limits).unwrap()
    }

    fn sample(
        mut writer: GraphReceiptWriter,
        names: &[&str],
    ) -> Result<GraphReceiptDigest, GraphReceiptError> {
        writer.record(4, |row| {
            row.field(2, |value| {
                value.sequence(names.len(), |items| {
                    for name in names {
                        items.item(|value| value.text(name))?;
                    }
                    Ok(())
                })
            })?;
            row.field(3, |value| value.present(|value| value.bytes(b"")))
        })?;
        writer.finish()
    }

    #[test]
    fn byte_parts_preserve_contiguous_preimage_and_limits() {
        let mut contiguous = writer(LIMITS);
        contiguous
            .record(1, |row| row.field(1, |value| value.bytes(b"abc")))
            .unwrap();
        let contiguous = contiguous.finish().unwrap();
        let mut borrowed = writer(GraphReceiptLimits::new(1, 3, contiguous.encoded_bytes, 10));
        borrowed
            .record(1, |row| {
                row.field(1, |value| value.bytes_parts([b"ab", b"", b"c"]))
            })
            .unwrap();
        assert_eq!(borrowed.finish().unwrap(), contiguous);

        let mut refused = writer(GraphReceiptLimits::new(
            1,
            3,
            contiguous.encoded_bytes - 1,
            10,
        ));
        let result = refused
            .record(1, |row| {
                row.field(1, |value| value.bytes_parts([b"a", b"bc"]))
            })
            .and_then(|()| refused.finish());
        assert_eq!(
            result,
            Err(GraphReceiptError::Limit(GraphReceiptLimit::Bytes))
        );
        let mut refused = writer(LIMITS);
        assert!(matches!(
            refused.record(1, |row| row.field(1, |value| value.bytes_parts([b""; 9]))),
            Err(GraphReceiptError::Unsupported("byte value part count"))
        ));
    }

    #[test]
    fn versioned_preimage_preserves_order_and_duplicate_values() {
        let first = sample(writer(LIMITS), &["ab", "c", "c"]).unwrap();
        let preimage = b"slug.graph-receipt\x00\x00\x01\x01\x0dloading-edges\
            \x01\x00\x04\x02\x00\x02\x04\x00\x00\x00\x00\x00\x00\x00\x03\
            \x06\x00\x00\x00\x00\x00\x00\x00\x02ab\
            \x06\x00\x00\x00\x00\x00\x00\x00\x01c\
            \x06\x00\x00\x00\x00\x00\x00\x00\x01c\
            \x02\x00\x03\x0b\x05\x00\x00\x00\x00\x00\x00\x00\x00\
            \x03\x0c\x00\x00\x00\x00\x00\x00\x00\x01";
        assert_eq!(first.encoded_bytes, preimage.len());
        assert_eq!(first.sha256, <[u8; 32]>::from(Sha256::digest(preimage)));
        assert_ne!(
            first.sha256,
            sample(writer(LIMITS), &["c", "ab", "c"]).unwrap().sha256
        );
        assert_ne!(
            first.sha256,
            sample(writer(LIMITS), &["ab", "c"]).unwrap().sha256
        );
        let other =
            GraphReceiptWriter::new(GraphReceiptVerb::Cquery, "loading-edges", LIMITS).unwrap();
        assert_ne!(
            first.sha256,
            sample(other, &["ab", "c", "c"]).unwrap().sha256
        );
    }

    #[test]
    fn streaming_sequence_binds_count_order_and_sticky_bound() {
        let stream = |mut writer: GraphReceiptWriter, maximum, items: &[&str]| {
            writer.record(1, |row| {
                row.field(1, |value| {
                    value.streaming_sequence(maximum, |stream| {
                        for item in items {
                            stream.item(|value| value.text(item))?;
                        }
                        Ok(())
                    })
                })
            })?;
            writer.finish()
        };
        let items = &["a", "", "a"];
        let complete = stream(writer(LIMITS), 3, items).unwrap();
        assert_eq!((complete.rows, complete.visits), (1, 6));
        let preimage = b"slug.graph-receipt\x00\x00\x01\x01\x0dloading-edges\
            \x01\x00\x01\x02\x00\x01\x0d\
            \x06\x00\x00\x00\x00\x00\x00\x00\x01a\
            \x06\x00\x00\x00\x00\x00\x00\x00\x00\
            \x06\x00\x00\x00\x00\x00\x00\x00\x01a\
            \x0e\x00\x00\x00\x00\x00\x00\x00\x03\
            \x03\x0c\x00\x00\x00\x00\x00\x00\x00\x01";
        assert_eq!(complete.encoded_bytes, preimage.len());
        assert_eq!(complete.sha256, <[u8; 32]>::from(Sha256::digest(preimage)));
        let exact = GraphReceiptLimits::new(1, 6, complete.encoded_bytes, 2);
        assert_eq!(stream(writer(exact), 3, items), Ok(complete));
        assert_ne!(stream(writer(exact), 3, &["a", "a", ""]).unwrap(), complete);
        assert_eq!(
            stream(writer(exact), 2, items),
            Err(GraphReceiptError::Limit(GraphReceiptLimit::Rows)),
        );
        for (limits, refusal) in [
            (
                GraphReceiptLimits { visits: 5, ..exact },
                GraphReceiptLimit::Visits,
            ),
            (
                GraphReceiptLimits {
                    encoded_bytes: complete.encoded_bytes - 1,
                    ..exact
                },
                GraphReceiptLimit::Bytes,
            ),
        ] {
            assert_eq!(
                stream(writer(limits), 3, items),
                Err(GraphReceiptError::Limit(refusal))
            );
        }

        let mut refused = writer(LIMITS);
        assert_eq!(
            refused.record(1, |row| row.field(1, |value| value.streaming_sequence(
                0,
                |stream| {
                    let _ = stream.item(|value| value.text("excess"));
                    Ok(())
                }
            ))),
            Err(GraphReceiptError::Limit(GraphReceiptLimit::Rows)),
        );
        assert_eq!(
            refused.finish(),
            Err(GraphReceiptError::Limit(GraphReceiptLimit::Rows))
        );
    }

    #[test]
    fn duplicate_fields_and_incomplete_sequences_are_sticky() {
        for tag in [1, 2] {
            let mut writer = writer(LIMITS);
            assert_eq!(
                writer.record(4, |row| {
                    row.field(2, |value| value.absent())?;
                    let _ = row.field(tag, |value| value.absent());
                    Ok(())
                }),
                Err(GraphReceiptError::FieldOrder)
            );
            assert_eq!(writer.finish(), Err(GraphReceiptError::FieldOrder));
        }
        let mut writer = writer(LIMITS);
        assert_eq!(
            writer.record(4, |row| {
                row.field(2, |value| value.sequence(1, |_| Ok(())))
            }),
            Err(GraphReceiptError::SequenceLength)
        );
        assert_eq!(writer.finish(), Err(GraphReceiptError::SequenceLength));
    }

    #[test]
    fn byte_row_visit_and_depth_boundaries_refuse_one_more() {
        let names = &["one"];
        let expected = sample(writer(LIMITS), names).unwrap();
        let exact =
            GraphReceiptLimits::new(expected.rows, expected.visits, expected.encoded_bytes, 2);
        assert_eq!(sample(writer(exact), names), Ok(expected));
        for (limits, refusal) in [
            (
                GraphReceiptLimits { rows: 0, ..exact },
                GraphReceiptLimit::Rows,
            ),
            (
                GraphReceiptLimits {
                    visits: expected.visits - 1,
                    ..exact
                },
                GraphReceiptLimit::Visits,
            ),
            (
                GraphReceiptLimits {
                    encoded_bytes: expected.encoded_bytes - 1,
                    ..exact
                },
                GraphReceiptLimit::Bytes,
            ),
            (
                GraphReceiptLimits { depth: 1, ..exact },
                GraphReceiptLimit::Depth,
            ),
        ] {
            assert_eq!(
                sample(writer(limits), names),
                Err(GraphReceiptError::Limit(refusal))
            );
        }
    }
}
