//! Opt-in contributor coordinates for the selected release Rustc mapper.

use std::cmp::Ordering;
use std::mem::size_of;

use compact_str::CompactString;
use serde_json::Value;
use serde_json::json;
use sha2::Digest;
use sha2::Sha256;
use slug_build_api_v2::ActionOutputKind;
use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::AnalysisValue;
use slug_build_api_v2::AnalysisValueKind;
use slug_build_api_v2::PublishedNode;

use super::MAX_ACTIONS;
use super::MAX_OUTPUTS;
use super::MAX_PATH_BYTES;
use super::Producers;

// This optional fixture proof has its own bounded scratch. The ordinary
// declarations and render receipt never borrow from this observation.
const MAX_CONTRIBUTORS: usize = 4096;
const MAX_GROUP_WORK: usize = 2_000_000;
const MAX_GROUP_TEXT: usize = 1 << 20;
const MAX_SCRATCH: usize = 128 << 10;
const MAGIC: &[u8; 8] = b"SLUGDS\x01\0";
const HEADER_BYTES: usize = 12;
const ROW_BYTES: usize = 6;
const PREFIX: &[u8] = b"-Ldependency=";

pub(super) struct Projection {
    stream: Vec<u8>,
    contributor_count: usize,
    group_count: usize,
    word_bytes: usize,
    word_digest: [u8; 32],
}

impl Projection {
    pub(super) fn into_group_stream(self) -> Vec<u8> {
        self.stream
    }

    pub(super) fn report(
        &self,
        groups: usize,
        bytes: usize,
        digest: [u8; 32],
    ) -> Result<Value, &'static str> {
        if (groups, bytes, digest) != (self.group_count, self.word_bytes, self.word_digest) {
            return Err("rustc_contributor_range_mismatch");
        }
        let size = self.stream.len();
        let digest = Sha256::digest(&self.stream);
        Ok(json!({
            "status": "observed",
            "scope": "slug_local_declared_producers",
            "contributors": self.contributor_count,
            "directories": self.group_count,
            "group_stream_digest": format!("{digest:x}/{size}"),
        }))
    }
}

fn crate_output(input: &AnalysisValue) -> Option<&AnalysisArtifact> {
    let AnalysisValueKind::Provider(provider) = input.kind() else {
        return None;
    };
    let original = provider.original_origin()?;
    if !provider.identity().user_id().is_some_and(|id| {
        id.source_label() == "@@rules_rust+//rust/private:providers.bzl"
            && id.exported_name() == "CrateInfo"
    }) || original.original_slot().is_none()
        || !matches!(original.node(), PublishedNode::Provider(row)
            if row.has_schema && row.identity.as_ref() == provider.identity() && row.files_to_run.is_none())
    {
        return None;
    }
    let AnalysisValueKind::Artifact(artifact) = provider.field("output")?.kind() else {
        return None;
    };
    Some(artifact)
}

pub(super) fn observe(
    inputs: &[AnalysisValue],
    mapped: &[CompactString],
    producers: &Producers<'_>,
) -> Result<Projection, &'static str> {
    let count = inputs.len();
    if count == 0 || count > MAX_CONTRIBUTORS || count != mapped.len() {
        return Err("rustc_contributor_batch_shape");
    }
    let stream_bytes = HEADER_BYTES + ROW_BYTES * count;
    let mut groups = Vec::new();
    let mut stream = Vec::new();
    if MAX_SCRATCH < stream_bytes + (size_of::<(&str, u16)>() * count) {
        return Err("rustc_contributor_scratch");
    }
    groups
        .try_reserve_exact(count)
        .map_err(|_| "rustc_contributor_scratch")?;
    stream
        .try_reserve_exact(stream_bytes)
        .map_err(|_| "rustc_contributor_scratch")?;
    if MAX_SCRATCH < stream.capacity() + (size_of::<(&str, u16)>() * groups.capacity()) {
        return Err("rustc_contributor_scratch");
    }
    stream.extend_from_slice(MAGIC);
    stream.extend_from_slice(&(count as u16).to_be_bytes());
    stream.extend_from_slice(&[0; 2]);
    let mut word_hash = Sha256::new();
    let mut word_bytes = 0usize;
    let mut total_text = 0usize;
    let mut work = MAX_GROUP_WORK;
    for (input, mapped) in inputs.iter().zip(mapped) {
        let Some(AnalysisArtifact::Derived { owner, output }) = crate_output(input) else {
            return Err("rustc_contributor_output");
        };
        if output.kind() != ActionOutputKind::File || output.path().len() > MAX_PATH_BYTES {
            return Err("rustc_contributor_output");
        }
        let (dirname, _) = output
            .path()
            .rsplit_once('/')
            .ok_or("rustc_contributor_dirname")?;
        total_text = total_text
            .checked_add(dirname.len())
            .filter(|&v| v <= MAX_GROUP_TEXT)
            .ok_or("rustc_contributor_text_limit")?;
        debit(&mut work, 1 + output.path().len())?;
        if dirname.is_empty()
            || !dirname.is_ascii()
            || mapped.as_str() != dirname
            || dirname
                .bytes()
                .any(|byte| matches!(byte, 0 | b'\r' | b'\n'))
        {
            return Err("rustc_contributor_dirname");
        }
        let producer = producers
            .get(&(owner.clone(), output))
            .ok_or("rustc_contributor_producer")?;
        let ordinal = producer.ordinal as usize;
        let raw_slot = producer.slot as usize;
        if ordinal >= MAX_ACTIONS
            || raw_slot >= MAX_OUTPUTS
            || !producer.declaration.spawn_spec().is_some_and(|spec| {
                spec.mnemonic() == "Rustc" && spec.outputs().get(raw_slot) == Some(output)
            })
        {
            return Err("rustc_contributor_producer");
        }
        let (group, is_new) = dirname_group(&mut groups, dirname, &mut work)?;
        if is_new {
            word_bytes += PREFIX.len() + dirname.len() + 1;
            if word_bytes > MAX_GROUP_TEXT {
                return Err("rustc_contributor_text_limit");
            }
            word_hash.update(PREFIX);
            word_hash.update(dirname.as_bytes());
            word_hash.update(b"\n");
        }
        stream.extend_from_slice(&(ordinal as u16).to_be_bytes());
        stream.extend_from_slice(&(raw_slot as u16).to_be_bytes());
        stream.extend_from_slice(&group.to_be_bytes());
    }
    let group_count = groups.len();
    stream[10..12].copy_from_slice(&(group_count as u16).to_be_bytes());
    Ok(Projection {
        stream,
        contributor_count: count,
        group_count,
        word_bytes,
        word_digest: word_hash.finalize().into(),
    })
}

fn debit(work: &mut usize, amount: usize) -> Result<(), &'static str> {
    *work = work
        .checked_sub(amount)
        .ok_or("rustc_contributor_work_limit")?;
    Ok(())
}

fn dirname_group<'a>(
    sorted: &mut Vec<(&'a str, u16)>,
    dirname: &'a str,
    work: &mut usize,
) -> Result<(u16, bool), &'static str> {
    let mut lower = 0;
    let mut upper = sorted.len();
    while lower < upper {
        let middle = lower + (upper - lower) / 2;
        let (candidate, ordinal) = sorted[middle];
        debit(work, 1 + candidate.len().min(dirname.len()))?;
        match candidate.cmp(dirname) {
            Ordering::Equal => return Ok((ordinal, false)),
            Ordering::Less => lower = middle + 1,
            Ordering::Greater => upper = middle,
        }
    }
    debit(work, 1 + sorted.len() - lower)?;
    let ordinal = sorted.len() as u16;
    sorted.insert(lower, (dirname, ordinal));
    Ok((ordinal, true))
}

#[test]
fn dirname_groups_keep_first_order_and_refuse_unpaid_insert() {
    let mut groups = Vec::with_capacity(3);
    let mut work = 8;
    assert_eq!(dirname_group(&mut groups, "b", &mut work), Ok((0, true)));
    assert_eq!(dirname_group(&mut groups, "a", &mut work), Ok((1, true)));
    assert_eq!(dirname_group(&mut groups, "b", &mut work), Ok((0, false)));
    assert_eq!(work, 1);
    assert_eq!(
        dirname_group(&mut groups, "c", &mut work),
        Err("rustc_contributor_work_limit")
    );
    assert_eq!(groups, [("a", 1), ("b", 0)]);
}
