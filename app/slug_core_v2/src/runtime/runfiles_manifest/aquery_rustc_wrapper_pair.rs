//! Compare the selected process-wrapper File words against a pinned Bazel capture.

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::edges::{EdgeGraph, InputRef, PackedInputRef};
use super::cargo_build_script_fields::FieldArtifactId;
use super::inventory::OutputPath;
use super::BuildCommandEvaluation;
use crate::runtime::aquery_receipt::{CacheExternContributor, RustcCallRangeObservation, cache_extern_contributors_match};
use slug_build_api_v2::ActionOutputKind;
use crate::runtime::aquery_receipt::rustc_wrapper::{
    ArtifactSlot, LogicalWords, MAX_ENV_FILES, MAX_FILES, MAX_LOGICAL_SIDECAR, MAX_TREE_ROLES, MAX_WORDS, Observation, TreeRole, primary_role_name,
};

pub(super) const CACHE_OWNER: &str = crate::runtime::aquery_receipt::CACHE_RUSTC_OWNER;
pub(super) const WRAPPER_OWNER: &str = "@@rules_rust+//util/process_wrapper:process_wrapper";
const MAX_ACTIONS: usize = 8;
const INVALID: &str = "rustc_wrapper_bazel_sidecar";
const PAIR: &str = "rustc_wrapper_producer_pair";

fn token(value: &Value) -> Result<&str, &'static str> {
    value.as_str().filter(|text| text.len() == 64 && text.bytes().all(|b|
        b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
    )).ok_or(INVALID)
}

fn positive(value: &Value) -> Result<u32, &'static str> {
    value.as_u64().and_then(|id| u32::try_from(id).ok()).filter(|&id| id != 0).ok_or(INVALID)
}

pub(super) const SOURCE_PATH: &str = "app/slug_reapi_cache_v2/src/lib.rs";
const SOURCE_LABEL: &str = "@@//app/slug_reapi_cache_v2:src/lib.rs";

pub(super) struct BazelPathRoles {
    pub(super) positions: [u16; 2],
    pub(super) source: u32,
    pub(super) donor: u32,
    pub(super) compiler: u32,
}

pub(super) struct BazelBoundPathRoles {
    pub(super) positions: [u16; 2],
    pub(super) source: u32,
    pub(super) donor: PackedInputRef,
    pub(super) compiler: Option<(PackedInputRef, [u8; 32])>,
}

const CONTRIBUTOR: &str = "rustc_cache_contributor_pair";

struct ExternRow {
    alias: bool,
    name: String,
    object: u32,
    input: u32,
    role: u8,
    group: u16,
}

struct ContributorRows {
    ranges: [[usize; 2]; 2],
    externs: Vec<ExternRow>,
    dirnames: Vec<(u32, u16)>,
    evidence: [u8; 32],
}

struct BoundContributors {
    externs: Vec<(PackedInputRef, PackedInputRef)>,
    dirnames: Vec<PackedInputRef>,
}

use crate::runtime::aquery_receipt::rustc_wrapper::{MAX_STDLIB_FILES,StdlibSearchObservation};
const STDLIB_SEARCH: &str="rustc_stdlib_search_pair";

pub(super) struct BoundStdlibSearch {
    range:[usize;2],
    // Unordered same-donor inputs. Both consumers pair by operand position
    // and translated producer, then digest in the observed local order.
    members:Vec<(usize,PackedInputRef)>,
}

fn stdlib_debit(work:&mut usize,amount:usize)->Result<(),&'static str> {
    *work=work.checked_sub(amount).ok_or(STDLIB_SEARCH)?;
    Ok(())
}

// A bucket only selects candidates. Binding checks the full packed input;
// pairing checks the translated producer and the exact declared output.
struct StdlibBuckets {
    heads: [u8; MAX_STDLIB_FILES],
    next: [u8; MAX_STDLIB_FILES],
}

impl StdlibBuckets {
    fn new(work: &mut usize) -> Result<Self, &'static str> {
        const _: () = assert!(MAX_STDLIB_FILES <= u8::MAX as usize);
        stdlib_debit(work, 2 * MAX_STDLIB_FILES.div_ceil(64))?;
        Ok(Self { heads: [u8::MAX; MAX_STDLIB_FILES], next: [u8::MAX; MAX_STDLIB_FILES] })
    }

    fn bucket(at: usize, coordinate: usize) -> usize {
        (at ^ coordinate) % MAX_STDLIB_FILES
    }

    fn insert(&mut self, bucket: usize, index: usize) {
        self.next[index] = std::mem::replace(&mut self.heads[bucket], index as u8);
    }

    fn probe(&self, cursor: &mut u8, work: &mut usize) -> Result<Option<usize>, &'static str> {
        if *cursor == u8::MAX {
            return Ok(None);
        }
        stdlib_debit(work, 1)?;
        let index = usize::from(*cursor);
        *cursor = self.next[index];
        Ok(Some(index))
    }
}

fn bind_stdlib_search_words(
    words: &LogicalWords,
    source_position: usize,
    visit: impl FnOnce(
        &mut usize,
        &mut dyn FnMut(PackedInputRef, [u8; 32], &mut usize) -> Result<(), &'static str>,
    ) -> Result<(), &'static str>,
) -> Result<BoundStdlibSearch, &'static str> {
    let mut work = crate::runtime::aquery_receipt::RUSTC_FILE_ROLE_VISITS;
    bind_stdlib_search_words_metered(&mut work, words, source_position, visit)
}

pub(super) fn bind_stdlib_search_words_metered(
    work: &mut usize,
    words: &LogicalWords,
    source_position: usize,
    visit: impl FnOnce(
        &mut usize,
        &mut dyn FnMut(PackedInputRef, [u8; 32], &mut usize) -> Result<(), &'static str>,
    ) -> Result<(), &'static str>,
) -> Result<BoundStdlibSearch, &'static str> {
    stdlib_debit(work, words.hashes.len())?;
    let flag: [u8; 32] = Sha256::digest(b"-L").into();
    let mut positions = Vec::new();
    positions
        .try_reserve_exact(MAX_STDLIB_FILES)
        .map_err(|_| STDLIB_SEARCH)?;
    if positions.capacity() != MAX_STDLIB_FILES {
        return Err(STDLIB_SEARCH);
    }
    for (index, pair) in words.hashes.windows(2).enumerate() {
        if index > source_position && pair[0] == flag {
            if positions.len() == positions.capacity() {
                return Err(STDLIB_SEARCH);
            }
            positions.push((index + 1, pair[1]));
        }
    }
    let mut members: Vec<(usize, PackedInputRef)> = Vec::new();
    members
        .try_reserve_exact(MAX_STDLIB_FILES)
        .map_err(|_| STDLIB_SEARCH)?;
    if members.capacity() != MAX_STDLIB_FILES {
        return Err(STDLIB_SEARCH);
    }
    let mut buckets = StdlibBuckets::new(work)?;
    stdlib_debit(work, MAX_STDLIB_FILES.div_ceil(64))?;
    let mut matched = [false; MAX_STDLIB_FILES];
    visit(work, &mut |input, hash, work| {
        stdlib_debit(work, positions.len())?;
        let mut matching = positions.iter().enumerate().filter(|(_, row)| row.1 == hash);
        let Some((slot, &(position, _))) = matching.next() else {
            return Ok(());
        };
        if matching.next().is_some() || members.len() == members.capacity() {
            return Err(STDLIB_SEARCH);
        }
        let member = (position, input);
        // Pay the bucket lookup, insertion and append. Every collision
        // pays its own probe, including an exact duplicate.
        stdlib_debit(work, 1)?;
        let key = match input.unpack() {
            InputRef::Produced { action, output } => action ^ output,
            _ => 0,
        };
        let bucket = StdlibBuckets::bucket(position, key);
        let mut cursor = buckets.heads[bucket];
        while let Some(index) = buckets.probe(&mut cursor, work)? {
            if members[index] == member {
                return Err(STDLIB_SEARCH);
            }
        }
        stdlib_debit(work, 2)?;
        buckets.insert(bucket, members.len());
        members.push(member);
        matched[slot] = true;
        Ok(())
    })?;
    // Only matched directories determine the span. Other -L operands
    // may flank it, but no intervening word or unmatched group may split it.
    stdlib_debit(work, positions.len())?;
    let mut ordered = positions.iter().zip(&matched).filter_map(|(&(at, _), &hit)| hit.then_some(at));
    let first = ordered.next().ok_or(STDLIB_SEARCH)?;
    let mut position = first;
    for at in ordered {
        if at != position + 2 {
            return Err(STDLIB_SEARCH);
        }
        position = at;
    }
    Ok(BoundStdlibSearch {
        range: [first - 1, position + 1],
        members,
    })
}

pub(super) struct BazelWanted {
    primary: u32,
    pub(super) key: String,
    pub(super) configuration: String,
    pub(super) argv_sha256: String,
    logical_words: Option<LogicalWords>,
    env_files: Option<Vec<(u16, u32)>>,
    tree_roles: Option<Vec<(u16, TreeRole, u32)>>,
    contributors: Option<ContributorRows>,
    wrapper: u32,
    files: Vec<(u16, u32)>,
    pub(super) paths: Option<BazelPathRoles>,
}

pub(super) struct BazelBound {
    action: usize,
    primary_slot: usize,
    wrapper: PackedInputRef,
    files: Vec<(u16, PackedInputRef)>,
    paths: Option<Result<BazelBoundPathRoles, &'static str>>,
    contributors: Option<Result<BoundContributors, &'static str>>,
    env_files: Vec<(u16, PackedInputRef)>,
    tree_roles: Vec<(u16, TreeRole, PackedInputRef)>,
    stdlib_search: Option<Result<BoundStdlibSearch,&'static str>>,
}

impl BazelWanted {
    pub(super) fn wants_logical_words(&self) -> bool { self.logical_words.is_some() }

    pub(super) fn resolve(
        &self, action: usize, primary_slot: usize,
        paths: Option<Result<BazelBoundPathRoles, &'static str>>,
        mut lookup: impl FnMut(u32, bool) -> Result<PackedInputRef, &'static str>,
    ) -> Result<BazelBound, &'static str> {
        let wrapper = lookup(self.wrapper, true)?;
        let mut files = Vec::with_capacity(self.files.len());
        for &(position, id) in &self.files {
            files.push((position, lookup(id, false)?));
        }
        if self.paths.is_some() != paths.is_some() {
            return Err(INVALID);
        }
        Ok(BazelBound { action, primary_slot, wrapper, files, paths, contributors: None, env_files: Vec::new(), tree_roles: Vec::new(),stdlib_search:None })
    }

    pub(super) fn bind_env_files(
        &self, bound: &mut BazelBound,
        mut lookup: impl FnMut(u32) -> Result<(PackedInputRef, [u8; 32]), &'static str>,
    ) {
        let (Some(words), Some(files)) = (&self.logical_words, &self.env_files) else { return };
        for &(position, id) in files {
            let Ok((artifact, hash)) = lookup(id) else { continue };
            if words.hashes.get(usize::from(position)) == Some(&hash) {
                bound.env_files.push((position, artifact));
            }
        }
    }

    pub(super) fn bind_tree_roles(
        &self, bound: &mut BazelBound,
        mut lookup: impl FnMut(u32, TreeRole) -> Result<(PackedInputRef, [u8; 32]), &'static str>,
    ) {
        let (Some(words), Some(roles)) = (&self.logical_words, &self.tree_roles) else { return };
        for &(position, role, id) in roles {
            let Ok((artifact, hash)) = lookup(id, role) else { continue };
            if words.hashes.get(usize::from(position)) == Some(&hash) {
                bound.tree_roles.push((position, role, artifact));
            }
        }
    }

    pub(super) fn bind_stdlib_search(
        &self, bound:&mut BazelBound,
        visit:impl FnOnce(&mut usize,&mut dyn FnMut(PackedInputRef,[u8;32],&mut usize)->Result<(),&'static str>)->Result<(),&'static str>,
    ) {
        let (Some(words),Some(Ok(paths)))=(self.logical_words.as_ref(),bound.paths.as_ref()) else {return;};
        bound.stdlib_search=Some(bind_stdlib_search_words(words,usize::from(paths.positions[0]),visit));
    }

    pub(super) fn bind_contributors(
        &self, bound: &mut BazelBound,
        mut lookup: impl FnMut(u32, bool) -> Result<PackedInputRef, &'static str>,
    ) {
        bound.contributors = self.contributors.as_ref().map(|rows| {
            let mut externs = Vec::new();
            externs.try_reserve_exact(rows.externs.len()).map_err(|_| CONTRIBUTOR)?;
            for row in &rows.externs {
                externs.push((lookup(row.object, row.role == 0)?, lookup(row.input, true)?));
            }
            let mut dirnames = Vec::new();
            dirnames.try_reserve_exact(rows.dirnames.len()).map_err(|_| CONTRIBUTOR)?;
            for &(artifact, _) in &rows.dirnames {
                dirnames.push(lookup(artifact, true)?);
            }
            Ok(BoundContributors { externs, dirnames })
        });
    }
}

pub(super) struct BazelCapture {
    rows: Vec<(BazelWanted, Option<Result<BazelBound, &'static str>>)>,
    evidence: [u8; 32],
    logical_evidence: Option<[u8; 32]>,
    local_contributors: Option<Result<RustcCallRangeObservation, &'static str>>,
}

impl BazelCapture {
    pub(super) fn read(bytes: &[u8], graph: Option<&str>) -> Result<Self, &'static str> {
        if bytes.is_empty() || bytes.len() > 8 << 10 {
            return Err(INVALID);
        }
        let raw: Value = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
        let path_roles = match raw["version"].as_u64() {
            Some(1) => false,
            Some(2) => true,
            _ => return Err(INVALID),
        };
        // The supervised launcher stages canonical JSON. An ambiguous duplicate
        // key or alternate number representation cannot round-trip to it.
        if serde_json::to_vec(&raw).map_err(|_| INVALID)? != bytes
            || raw.as_object().is_none_or(|row| row.len() != 5)
            || raw["scope"].as_str() != Some("bazel_only")
            || Some(token(&raw["release_graph_sha256"])?) != graph
        {
            return Err(INVALID);
        }
        token(&raw["selected_aquery_sha256"])?;
        let rows = raw["actions"].as_array().filter(|rows| (1..=MAX_ACTIONS).contains(&rows.len())).ok_or(INVALID)?;
        let mut high = 0;
        let mut captured = Vec::with_capacity(rows.len());
        for raw in rows {
            if raw.as_object().is_none_or(|row| row.len() != 6 + 2 * usize::from(path_roles)) {
                return Err(INVALID);
            }
            let primary = positive(&raw["primary_artifact"])?;
            let wrapper = positive(&raw["wrapper_artifact"])?;
            if primary <= high || primary == wrapper {
                return Err(INVALID);
            }
            high = primary;
            let argv_sha256 = token(&raw["argv_sha256"])?.to_owned();
            let operands = raw["arg_files"].as_array().filter(|rows| rows.len() <= MAX_FILES).ok_or(INVALID)?;
            let mut files = Vec::with_capacity(operands.len());
            let mut next = 2;
            for operand in operands {
                let [position, id] = operand.as_array().ok_or(INVALID)?.as_slice() else { return Err(INVALID) };
                let position = positive(position)? as usize;
                let id = positive(id)?;
                if position < next || position >= MAX_WORDS || position % 2 != 0 || (id == primary || id == wrapper) {
                    return Err(INVALID);
                }
                next = position + 2;
                files.push((position as u16, id));
            }
            let paths = path_roles.then(|| {
                let [source_position, source] = raw["source_root"].as_array().ok_or(INVALID)?.as_slice() else {
                    return Err(INVALID);
                };
                let [donor_position, donor, compiler] = raw["sysroot_donor"].as_array().ok_or(INVALID)?.as_slice() else {
                    return Err(INVALID);
                };
                let (source_position, donor_position) = (positive(source_position)? as usize, positive(donor_position)? as usize);
                let (source, donor, compiler) = (positive(source)?, positive(donor)?, positive(compiler)?);
                if source_position < next || source_position % 2 != 1
                    || source_position >= donor_position || donor_position >= MAX_WORDS
                    || source == donor || source == compiler || donor == compiler
                    || [source, donor, compiler].iter().any(|id| {
                        *id == primary || *id == wrapper || files.iter().any(|&(_, operand)| operand == *id)
                    })
                {
                    return Err(INVALID);
                }
                Ok(BazelPathRoles { positions: [source_position as u16, donor_position as u16], source, donor, compiler })
            }).transpose()?;
            captured.push((BazelWanted {
                primary, wrapper, files, paths, argv_sha256, logical_words: None, env_files: None, tree_roles: None, contributors: None,
                key: token(&raw["action_key"])?.to_owned(),
                configuration: token(&raw["configuration_checksum"])?.to_owned(),
            }, None));
        }
        Ok(Self { rows: captured, evidence: Sha256::digest(bytes).into(), logical_evidence: None, local_contributors: None })
    }

    pub(super) fn wants_path_roles(&self) -> bool {
        self.rows[0].0.paths.is_some()
    }

    pub(super) fn with_logical_words(&mut self, bytes: &[u8]) -> Result<(), &'static str> {
        const OPEN: &str = "rustc_logical_word_custody";
        if bytes.is_empty() || bytes.len() > MAX_LOGICAL_SIDECAR || !self.wants_path_roles() {
            return Err(OPEN);
        }
        let raw: Value = serde_json::from_slice(bytes).map_err(|_| OPEN)?;
        if serde_json::to_vec(&raw).map_err(|_| OPEN)? != bytes
            || raw.as_object().is_none_or(|row| row.len() != 4)
            || raw["version"].as_u64() != Some(1)
            || raw["scope"].as_str() != Some("bazel_only")
            || raw["wrapper_sha256"].as_str() != Some(hex::encode(self.evidence).as_str())
        {
            return Err(OPEN);
        }
        let rows = raw["actions"].as_array().filter(|rows| rows.len() == self.rows.len()).ok_or(OPEN)?;
        let mut admitted = Vec::with_capacity(rows.len());
        let mut remaining = MAX_WORDS;
        let mut env_remaining = MAX_ENV_FILES;
        let mut tree_remaining = MAX_TREE_ROLES;
        for (row, (wanted, _)) in rows.iter().zip(&self.rows) {
            if row.as_object().is_none_or(|fields| fields.len() != 5 + usize::from(row.get("env_files").is_some()) + usize::from(row.get("directory_roles").is_some()))
                || row["primary_artifact"].as_u64() != Some(wanted.primary.into())
                || row["argv_sha256"].as_str() != Some(wanted.argv_sha256.as_str())
                || wanted.logical_words.is_some()
            {
                return Err(OPEN);
            }
            let raw_sha256 = hex::decode(token(&row["logical_sha256"])?)
                .ok().and_then(|bytes| bytes.try_into().ok()).ok_or(OPEN)?;
            let packed = row["word_sha256s"].as_str().filter(|value| !value.is_empty()
                && value.len() % 64 == 0 && value.len() / 64 <= remaining
                && value.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))).ok_or(OPEN)?;
            let count = packed.len() / 64;
            remaining -= count;
            let mut hashes = Vec::new();
            hashes.try_reserve_exact(count).map_err(|_| OPEN)?;
            for chunk in packed.as_bytes().chunks_exact(64) {
                let mut word = [0; 32];
                hex::decode_to_slice(chunk, &mut word).map_err(|_| OPEN)?;
                hashes.push(word);
            }
            let roles = row["primary_roles"].as_array().filter(|rows| rows.len() <= 6).ok_or(OPEN)?;
            let mut primary_roles = Vec::with_capacity(roles.len());
            for role in roles {
                let [position, name] = role.as_array().ok_or(OPEN)?.as_slice() else { return Err(OPEN) };
                let position = position.as_u64().and_then(|n| u16::try_from(n).ok())
                    .filter(|&n| n != 0 && usize::from(n) < count).ok_or(OPEN)?;
                let name = name.as_str().and_then(primary_role_name).ok_or(OPEN)?;
                if primary_roles.last().is_some_and(|(prior, _)| *prior >= position)
                    || primary_roles.iter().any(|(_, prior)| *prior == name)
                {
                    return Err(OPEN);
                }
                primary_roles.push((position, name));
            }
            let env_files = row.get("env_files").map(|rows| {
                let rows = rows.as_array().filter(|rows| rows.len() <= env_remaining).ok_or(OPEN)?;
                env_remaining -= rows.len();
                let mut files = Vec::with_capacity(rows.len());
                for row in rows {
                    let [position, id] = row.as_array().ok_or(OPEN)?.as_slice() else { return Err(OPEN) };
                    let position = position.as_u64().and_then(|n| u16::try_from(n).ok())
                        .filter(|&n| n >= 2 && n % 2 == 0 && usize::from(n) < count).ok_or(OPEN)?;
                    if wanted.paths.as_ref().is_none_or(|paths| position >= paths.positions[0].saturating_sub(2))
                        || files.last().is_some_and(|(prior, _)| *prior >= position)
                        || hashes[usize::from(position) - 1] != <[u8;32]>::from(Sha256::digest(b"--env-file"))
                        || primary_roles.iter().any(|(prior, _)| *prior == position)
                    { return Err(OPEN); }
                    files.push((position, positive(id)?));
                }
                Ok(files)
            }).transpose()?;
            let tree_roles = row.get("directory_roles").map(|rows| {
                let rows = rows.as_array().filter(|rows| rows.len() <= tree_remaining).ok_or(OPEN)?;
                tree_remaining -= rows.len();
                let mut roles = Vec::with_capacity(rows.len());
                for row in rows {
                    let [position, name, id] = row.as_array().ok_or(OPEN)?.as_slice() else { return Err(OPEN) };
                    let role = name.as_str().and_then(TreeRole::from_name).ok_or(OPEN)?;
                    let position = position.as_u64().and_then(|n| u16::try_from(n).ok())
                        .filter(|&n| n >= 2 && n % 2 == 0 && usize::from(n) < count).ok_or(OPEN)?;
                    if wanted.paths.as_ref().is_none_or(|paths| position >= paths.positions[0].saturating_sub(2))
                        || roles.last().is_some_and(|(prior, _, _)| *prior >= position)
                        || hashes[usize::from(position) - 1] != <[u8;32]>::from(Sha256::digest(role.flag().as_bytes()))
                        || primary_roles.iter().any(|(prior, _)| *prior == position)
                        || env_files.as_ref().is_some_and(|files| files.iter().any(|(prior, _)| *prior == position))
                    { return Err(OPEN); }
                    roles.push((position, role, positive(id)?));
                }
                Ok(roles)
            }).transpose()?;
            admitted.push((LogicalWords { raw_sha256, hashes, primary_roles, grammar: None }, env_files, tree_roles));
        }
        for ((wanted, _), (words, env_files, tree_roles)) in self.rows.iter_mut().zip(admitted) {
            wanted.env_files = env_files;
            wanted.tree_roles = tree_roles;
            wanted.logical_words = Some(words);
        }
        self.logical_evidence = Some(Sha256::digest(bytes).into());
        Ok(())
    }

    pub(super) fn with_contributors(&mut self, bytes: &[u8]) -> Result<(), &'static str> {
        if bytes.is_empty() || bytes.len() > 1 << 20 || self.rows.len() != 1 {
            return Err(CONTRIBUTOR);
        }
        let raw: Value = serde_json::from_slice(bytes).map_err(|_| CONTRIBUTOR)?;
        if serde_json::to_vec(&raw).map_err(|_| CONTRIBUTOR)? != bytes
            || raw.as_object().is_none_or(|row| row.len() != 5)
            || raw["version"].as_u64() != Some(1) || raw["scope"].as_str() != Some("bazel_only")
            || raw["wrapper_sha256"].as_str() != Some(hex::encode(self.evidence).as_str())
            || raw["logical_words_sha256"].as_str() != Some(hex::encode(self.logical_evidence.ok_or(CONTRIBUTOR)?).as_str())
        {
            return Err(CONTRIBUTOR);
        }
        let wanted = &mut self.rows[0].0;
        let words = wanted.logical_words.as_ref().ok_or(CONTRIBUTOR)?;
        let selected = &raw["selected"];
        if selected.as_object().is_none_or(|row| row.len() != 9)
            || selected["primary_artifact"].as_u64() != Some(u64::from(wanted.primary))
            || selected["argv_sha256"].as_str() != Some(wanted.argv_sha256.as_str())
            || selected["configuration_checksum"].as_str() != Some(wanted.configuration.as_str())
            || selected["logical_sha256"].as_str() != Some(hex::encode(words.raw_sha256).as_str())
        {
            return Err(CONTRIBUTOR);
        }
        token(&selected["configured_sha256"])?;
        let range = |name: &str| -> Result<[usize; 2], &'static str> {
            let [start, end] = selected[name].as_array().ok_or(CONTRIBUTOR)?.as_slice() else { return Err(CONTRIBUTOR) };
            let start = positive(start)? as usize;
            let end = positive(end)? as usize;
            if start >= end || end > words.hashes.len() { return Err(CONTRIBUTOR) }
            Ok([start, end])
        };
        let ranges = [range("extern_range")?, range("dirname_range")?];
        if ranges[0][1] != ranges[1][0] { return Err(CONTRIBUTOR) }
        let arrays = |name: &str| selected[name].as_array().filter(|rows| (1..=4096).contains(&rows.len())).ok_or(CONTRIBUTOR);
        let rows = arrays("extern")?;
        let dirs = arrays("dirnames")?;
        if rows.len() + dirs.len() > 4096 { return Err(CONTRIBUTOR) }
        let mut externs = Vec::new();
        externs.try_reserve_exact(rows.len()).map_err(|_| CONTRIBUTOR)?;
        let mut dirnames = Vec::new();
        dirnames.try_reserve_exact(dirs.len()).map_err(|_| CONTRIBUTOR)?;
        let group = |value: &Value, next: &mut u16| -> Result<u16, &'static str> {
            let group = value.as_u64().and_then(|n| u16::try_from(n).ok()).filter(|n| *n <= *next).ok_or(CONTRIBUTOR)?;
            *next += u16::from(group == *next);
            Ok(group)
        };
        let mut next = 0;
        for row in rows {
            let [alias, name, object, input, role, ordinal] = row.as_array().ok_or(CONTRIBUTOR)?.as_slice() else { return Err(CONTRIBUTOR) };
            let role = role.as_u64().and_then(|n| u8::try_from(n).ok()).filter(|&n| n <= 2).ok_or(CONTRIBUTOR)?;
            let name = name.as_str().filter(|name| !name.is_empty() && name.len() <= 4096
                && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')).ok_or(CONTRIBUTOR)?;
            externs.push(ExternRow { alias: alias.as_bool().ok_or(CONTRIBUTOR)?, name: name.to_owned(),
                object: positive(object)?, input: positive(input)?, role, group: group(ordinal, &mut next)? });
        }
        if usize::from(next) != ranges[0][1] - ranges[0][0] { return Err(CONTRIBUTOR) }
        next = 0;
        for row in dirs {
            let [artifact, ordinal] = row.as_array().ok_or(CONTRIBUTOR)?.as_slice() else { return Err(CONTRIBUTOR) };
            dirnames.push((positive(artifact)?, group(ordinal, &mut next)?));
        }
        if usize::from(next) != ranges[1][1] - ranges[1][0] { return Err(CONTRIBUTOR) }
        wanted.contributors = Some(ContributorRows { ranges, externs, dirnames, evidence: Sha256::digest(bytes).into() });
        Ok(())
    }

    pub(super) fn wants_contributors(&self) -> bool {
        self.rows[0].0.contributors.is_some()
    }

    pub(super) fn set_local_contributors(&mut self, value: Result<RustcCallRangeObservation, &'static str>) {
        self.local_contributors = Some(value);
    }

    pub(super) fn wants_logical_words(&self) -> bool {
        self.rows[0].0.logical_words.is_some()
    }

    pub(super) fn observe(
        &mut self, primary: u32, resolve: impl FnOnce(&BazelWanted) -> Result<BazelBound, &'static str>,
    ) {
        if let Some((request, outcome)) = self.rows.iter_mut().find(|(request, _)| request.primary == primary) {
            *outcome = Some(if outcome.is_some() { Err(INVALID) } else { resolve(request) });
        }
    }

    pub(super) fn compare(
        self, bazel: &EdgeGraph, slug: &EdgeGraph, counterparts: &[usize], observed: Observation<'_>,
    ) -> Result<Value, &'static str> {
        self.compare_with_evaluation(bazel, slug, counterparts, observed, None)
    }

    pub(super) fn compare_with_evaluation(
        self, bazel: &EdgeGraph, slug: &EdgeGraph, counterparts: &[usize], observed: Observation<'_>,
        evaluation: Option<&BuildCommandEvaluation>,
    ) -> Result<Value, &'static str> {
        let selected = observed.primary.producer;
        let mut candidate = None;
        for (wanted, row) in self.rows {
            let row = row.ok_or(INVALID)??;
            if counterparts.get(row.action).copied() == Some(selected) && candidate.replace((wanted, row)).is_some() {
                return Err(PAIR);
            }
        }
        let (wanted, row) = candidate.ok_or(PAIR)?;
        if observed.files.is_empty() || row.files.len() != observed.files.len() {
            return Err(PAIR);
        }
        let primary = InputRef::Produced { action: row.action, output: row.primary_slot }.pack()?;
        let paired_primary = pair_output(bazel, slug, counterparts, primary, &observed.primary)?;
        let wrapper = pair_output(bazel, slug, counterparts, row.wrapper, &observed.wrapper)?;
        if !has_input(bazel, row.action, row.wrapper) || !has_input(slug, selected, wrapper) {
            return Err(PAIR);
        }
        let mut logical_roles = wanted.logical_words.as_ref().map(|_| [Vec::with_capacity(MAX_FILES + 7), Vec::with_capacity(MAX_FILES + 7)]);
        if let Some(roles) = logical_roles.as_mut() {
            let identity = logical_artifact(wrapper)?;
            for side in roles { side.push(WordRole { position: 0, identity, affix: "wrapper_executable" }); }
        }
        let mut digest = Sha256::new();
        digest.update(b"slug.stage103.cache-rustc-wrapper-file-words\0v1");
        digest.update(self.evidence);
        digest.update(observed.declarations);
        digest.update((row.action as u16).to_be_bytes());
        digest.update((selected as u16).to_be_bytes());
        digest.update((row.files.len() as u16).to_be_bytes());
        for (index, ((position, bazel_file), slug_file)) in row.files.iter().zip(&observed.files).enumerate() {
            let paired = pair_output(bazel, slug, counterparts, *bazel_file, slug_file)?;
            if !has_input(bazel, row.action, *bazel_file) || !has_input(slug, selected, paired) {
                return Err(PAIR);
            }
            let InputRef::Produced { action, output } = paired.unpack() else { return Err(PAIR) };
            if let Some([left, right]) = logical_roles.as_mut() {
                let identity = WordIdentity::Artifact(FieldArtifactId::Produced { action, output });
                left.push(WordRole { position: usize::from(*position), identity, affix: "--arg-file" });
                right.push(WordRole { position: observed.range.start + 2 * index + 1, identity, affix: "--arg-file" });
            }
            digest.update(position.to_be_bytes());
            digest.update(((observed.range.start + 2 * index + 1) as u16).to_be_bytes());
            digest.update((action as u16).to_be_bytes());
            digest.update((output as u16).to_be_bytes());
        }
        let mut result = json!({
            "matched": true, "scope": "cache_rustc_wrapper_file_words",
            "bazel_action": row.action, "slug_action": selected,
            "operands": row.files.len(), "sha256": hex::encode(digest.finalize()),
        });
        let mut stdlib_donors=None;
        match (row.paths, observed.paths) {
            (None, None) => {}
            (Some(left), Some(right)) => {
                let link = right.as_ref().ok().and_then(|right| right.parameter_link.as_ref())
                    .map(|link| {
                        let parameter = &link.parameter;
                        json!({
                            "matched": true, "scope": "cache_rustc_same_render_parameter",
                            "sidecar_sha256": hex::encode(self.evidence),
                            "bazel_action": row.action, "slug_action": selected,
                            "bazel_configuration": wanted.configuration,
                            "bazel_action_key": wanted.key, "bazel_argv_sha256": wanted.argv_sha256,
                            "primary_artifact": wanted.primary,
                            "declarations_sha256": hex::encode(observed.declarations),
                            "configuration": link.configuration,
                            "primary": parameter.primary, "path": parameter.path,
                            "argument": parameter.argument, "digest": parameter.digest,
                            "lines": parameter.lines, "argv_sha256": parameter.argv_sha256,
                        })
                    });
                let paths = (|| {
                    let left = left?;
                    let right = right?;
                    if right.source != &slug_identity_v2::CanonicalLabel::parse(SOURCE_LABEL).expect("fixed cache Source label")
                        || bazel.source_paths.get(left.source as usize).map(String::as_str) != Some(SOURCE_PATH)
                        || bazel.actions[row.action].source_inputs.binary_search(&left.source).is_err()
                        || !slug.actions[selected].source_inputs.iter().any(|&index| {
                            slug.source_paths.get(index as usize).map(String::as_str) == Some(SOURCE_PATH)
                        })
                    {
                        return Err("rustc_wrapper_source_pair");
                    }
                    let InputRef::Produced { action: bazel_producer, output: bazel_output } = left.donor.unpack() else { return Err(PAIR) };
                    let paired_donor=pair_output(bazel, slug, counterparts, left.donor, &right.donor)?;
                    let InputRef::Produced { action: slug_producer, output: slug_output } = paired_donor.unpack() else { return Err(PAIR) };
                    stdlib_donors=Some((left.donor,paired_donor));
                    if let Some([lhs, rhs]) = logical_roles.as_mut() {
                        let source = WordIdentity::Artifact(FieldArtifactId::Source(SOURCE_PATH));
                        let donor = WordIdentity::Artifact(FieldArtifactId::Produced { action: slug_producer, output: slug_output });
                        lhs.push(WordRole { position: usize::from(left.positions[0]), identity: source, affix: "crate_root" });
                        rhs.push(WordRole { position: usize::from(right.source_position), identity: source, affix: "crate_root" });
                        lhs.push(WordRole { position: usize::from(left.positions[1]), identity: donor, affix: "--sysroot=dirname" });
                        rhs.push(WordRole { position: usize::from(right.donor_position), identity: donor, affix: "--sysroot=dirname" });
                        let left_position = usize::from(left.positions[0]).checked_sub(1).ok_or(PAIR)?;
                        let right_position = usize::from(right.source_position).checked_sub(1).ok_or(PAIR)?;
                        let comparison = (|| {
                            let (left_compiler, left_hash) = left.compiler.ok_or("rustc_compiler_bazel_file")?;
                            let (position, right_compiler) = right.compiler.as_ref().ok_or("rustc_compiler_slug_file")?;
                            let left_words = wanted.logical_words.as_ref().ok_or(PAIR)?;
                            let right_words = observed.logical_words.as_ref().and_then(|result| result.as_ref().ok()).ok_or(PAIR)?;
                            let right_hash: [u8; 32] = Sha256::digest(right_compiler.output.path().as_bytes()).into();
                            if left_position != right_position || usize::from(*position) != right_position
                                || left_words.hashes.get(left_position) != Some(&left_hash)
                                || right_words.hashes.get(right_position) != Some(&right_hash)
                            { return Err("rustc_compiler_word_position"); }
                            let paired = pair_output(bazel, slug, counterparts, left_compiler, right_compiler)?;
                            if !has_input(bazel, row.action, left_compiler) || !has_input(slug, selected, paired) { return Err(PAIR); }
                            let InputRef::Produced { action: left_action, output: left_output } = left_compiler.unpack() else { return Err(PAIR) };
                            let InputRef::Produced { action: right_action, output: right_output } = paired.unpack() else { return Err(PAIR) };
                            if bazel.actions[left_action].family != "ExecutableSymlink" || slug.actions[right_action].family != "ExecutableSymlink" { return Err(PAIR); }
                            let identity = logical_artifact(paired)?;
                            let evidence = self.logical_evidence.ok_or(PAIR)?;
                            Ok((identity, [left_action, left_output], [right_action, right_output], evidence, [left_words.raw_sha256, right_words.raw_sha256]))
                        })();
                        if let Ok((identity, _, _, _, _)) = &comparison {
                            lhs.push(WordRole { position: left_position, identity: *identity, affix: "rustc_compiler" });
                            rhs.push(WordRole { position: right_position, identity: *identity, affix: "rustc_compiler" });
                        }
                        result["compiler_word_role"] = match comparison {
                            Ok((_, left, right, logical_evidence, raw)) => json!({"matched": true, "scope": "cache_rustc_compiler_file",
                                "bazel_action": row.action, "slug_action": selected, "positions": [left_position, right_position],
                                "bazel_producer": left, "slug_producer": right, "sidecar_sha256": hex::encode(self.evidence),
                                "logical_sidecar_sha256": hex::encode(logical_evidence), "raw_sha256": raw.map(hex::encode),
                                "declarations_sha256": hex::encode(observed.declarations)}),
                            Err(reason) => json!({"matched": false, "reason": reason}),
                        };
                    }
                    let mut digest = Sha256::new();
                    digest.update(b"slug.stage103.cache-rustc-logical-path-roles\0v1");
                    digest.update(self.evidence);
                    digest.update(observed.declarations);
                    digest.update(right.donor_digest);
                    for coordinate in [row.action, selected, bazel_producer, bazel_output, slug_producer, slug_output] {
                        digest.update((coordinate as u32).to_be_bytes());
                    }
                    for position in [left.positions[0], right.source_position, left.positions[1], right.donor_position] {
                        digest.update(position.to_be_bytes());
                    }
                    Ok(json!({
                        "matched": true, "scope": "cache_rustc_logical_path_roles",
                        "bazel_action": row.action, "slug_action": selected,
                        "source_positions": [left.positions[0], right.source_position],
                        "sysroot_positions": [left.positions[1], right.donor_position],
                        "bazel_donor": [bazel_producer, bazel_output],
                        "slug_donor": [slug_producer, slug_output],
                        "sha256": hex::encode(digest.finalize()),
                    }))
                })();
                if paths.is_ok() && let Some(link) = link {
                    result["parameter_execution_link"] = link;
                }
                result["path_roles"] = paths.unwrap_or_else(|reason: &'static str| {
                    json!({"matched": false, "reason": reason})
                });
            }
            _ => return Err(INVALID),
        }
        if let Some(left_words) = wanted.logical_words {
            let logical = (|| {
                let right_words = observed.logical_words.ok_or("rustc_logical_word_observation")??;
                if result["path_roles"]["matched"] != true {
                    return Err("rustc_logical_word_path_roles");
                }
                let [mut left, mut right] = logical_roles.ok_or("rustc_logical_word_observation")?;
                if let Some(files) = &wanted.env_files {
                    let extra = files.len() + observed.env_files.len();
                    if extra > 2 * MAX_ENV_FILES { return Err(PAIR); }
                    left.try_reserve_exact(extra).map_err(|_| PAIR)?;
                    right.try_reserve_exact(extra).map_err(|_| PAIR)?;
                    for &(position, _) in files {
                        let identity = (|| {
                            let &(_, input) = row.env_files.iter().find(|(p, _)| *p == position)?;
                            let (_, rhs) = observed.env_files.iter().find(|(p, _)| *p == position)?;
                            let paired = pair_output(bazel, slug, counterparts, input, rhs).ok()?;
                            if !has_input(bazel, row.action, input) || !has_input(slug, selected, paired) { return None; }
                            logical_artifact(paired).ok()
                        })();
                        left.push(WordRole { position: usize::from(position), identity: identity.unwrap_or(WordIdentity::Unpaired), affix: "--env-file" });
                        if let Some(identity) = identity {
                            right.push(WordRole { position: usize::from(position), identity, affix: "--env-file" });
                        }
                    }
                    for (position, _) in observed.env_files {
                        if !right.iter().any(|row| row.position == usize::from(position)) {
                            right.push(WordRole { position: usize::from(position), identity: WordIdentity::Unpaired, affix: "--env-file" });
                        }
                    }
                }
                if let Some(roles) = &wanted.tree_roles {
                    let extra = roles.len() + observed.tree_roles.len();
                    if extra > 2 * MAX_TREE_ROLES { return Err(PAIR); }
                    left.try_reserve_exact(extra).map_err(|_| PAIR)?;
                    right.try_reserve_exact(extra).map_err(|_| PAIR)?;
                    for &(position, role, _) in roles {
                        let identity = (|| {
                            let &(_, _, input) = row.tree_roles.iter().find(|(p, r, _)| *p == position && *r == role)?;
                            let (_, _, rhs) = observed.tree_roles.iter().find(|(p, r, _)| *p == position && *r == role)?;
                            let paired = pair_output(bazel, slug, counterparts, input, rhs).ok()?;
                            if !has_input(bazel, row.action, input) || !has_input(slug, selected, paired) { return None; }
                            logical_artifact(paired).ok()
                        })();
                        left.push(WordRole { position: usize::from(position), identity: identity.unwrap_or(WordIdentity::Unpaired), affix: role.name() });
                        if let Some(identity) = identity {
                            right.push(WordRole { position: usize::from(position), identity, affix: role.name() });
                        }
                    }
                    for (position, role, _) in observed.tree_roles {
                        if !right.iter().any(|row| row.position == usize::from(position)) {
                            right.push(WordRole { position: usize::from(position), identity: WordIdentity::Unpaired, affix: role.name() });
                        }
                    }
                }
                if let Some(rows) = wanted.contributors {
                    let matched = (|| {
                        let bound = row.contributors.ok_or(CONTRIBUTOR)??;
                        let local = self.local_contributors.ok_or(CONTRIBUTOR)??;
                        let evaluation = evaluation.ok_or(CONTRIBUTOR)?;
                        let (ranges, cohort, aliases) = compare_contributors(evaluation, bazel, slug, counterparts,
                            row.action, selected, observed.declarations, &left_words, &right_words, &rows, &bound, &local)?;
                        // The selected extern request used the ordinary closed
                        // Bzl owner graph. Its bound-source registration digest
                        // is already linked to this exact rendered operand.
                        let proof = &local.report["extern"];
                        let mapper = &proof["retained_cache_mapper"];
                        let registration = json!({
                            "scope": "cache_rustc_extern_bound_source_v2",
                            "slug_action": selected, "bazel_action": row.action,
                            "declarations_sha256": proof["declarations_sha256"],
                            "coordinate": proof["coordinate"], "argv_range": proof["argv_range"],
                            "parameter_lines": proof["parameter_lines"], "parameter_path": proof["parameter_path"],
                            "parameter_digest": proof["parameter_digest"], "argv_sha256": proof["argv_sha256"],
                            "owner_source_registration_sha256": mapper["owner_source_registration_sha256"],
                            "mapper_sha256": mapper["sha256"]
                        });
                        Ok::<_, &'static str>((ranges, cohort, aliases, registration))
                    })();
                    if let Ok((ranges, cohort, _, registration)) = &matched {
                        result["bound_source_graph"] = registration.clone();
                        let extra = rows.ranges.iter().map(|range| range[1]-range[0]).sum::<usize>();
                        if left.len() + extra > MAX_WORDS || right.len() + extra > MAX_WORDS {
                            return Err(CONTRIBUTOR);
                        }
                        left.try_reserve_exact(extra).map_err(|_| CONTRIBUTOR)?;
                        right.try_reserve_exact(extra).map_err(|_| CONTRIBUTOR)?;
                        for (kind, (lhs, rhs)) in rows.ranges.iter().zip(ranges).enumerate() {
                            for (group, (a, b)) in (lhs[0]..lhs[1]).zip(rhs[0]..rhs[1]).enumerate() {
                                let identity = WordIdentity::Group { cohort: *cohort, group: group as u16 };
                                let affix = ["--extern=", "-Ldependency="][kind];
                                left.push(WordRole { position: a, identity, affix });
                                right.push(WordRole { position: b, identity, affix });
                            }
                        }
                    }
                    result["cache_contributors"] = match matched {
                        Ok((ranges, cohort, direct_alias_roles, _)) => json!({"matched": true, "scope": "cache_rustc_contributor_groups", "ranges": [rows.ranges, ranges],
                            "members": [rows.externs.len(), rows.dirnames.len()], "sha256": hex::encode(rows.evidence),
                            "cohort_sha256": hex::encode(cohort), "bazel_action": row.action, "slug_action": selected,
                            "direct_alias_roles":direct_alias_roles}),
                        Err(reason) => json!({"matched": false, "reason": reason}),
                    };
                }
                if row.stdlib_search.is_some() || observed.stdlib_search.is_some() {
                    let matched=(|| {
                        let bound=row.stdlib_search.ok_or(STDLIB_SEARCH)??;
                        let local=observed.stdlib_search.ok_or(STDLIB_SEARCH)??;
                        let donors=stdlib_donors.ok_or(STDLIB_SEARCH)?;
                        let (cohort,groups)=compare_stdlib_search(bazel,slug,counterparts,row.action,selected,donors,&bound,&local)?;
                        let evidence=self.logical_evidence.ok_or(STDLIB_SEARCH)?;
                        if left.len()+groups>MAX_WORDS || right.len()+groups>MAX_WORDS {return Err(STDLIB_SEARCH);}
                        for group in 0..groups {
                            let position=local.range[0]+2*group+1;
                            if position>=left_words.hashes.len() || position>=right_words.hashes.len()
                                || left.iter().any(|role|role.position==position) || right.iter().any(|role|role.position==position)
                                || left_words.primary_roles.iter().any(|&(at,_)|usize::from(at)==position)
                                || right_words.primary_roles.iter().any(|&(at,_)|usize::from(at)==position)
                            {return Err(STDLIB_SEARCH);}
                        }
                        left.try_reserve_exact(groups).map_err(|_|STDLIB_SEARCH)?;
                        right.try_reserve_exact(groups).map_err(|_|STDLIB_SEARCH)?;
                        for group in 0..groups {
                            let position=local.range[0]+2*group+1;
                            let identity=WordIdentity::Group {cohort,group:group as u16};
                            let role=WordRole {position,identity,affix:"-L:rust_std.dirname"};
                            left.push(role);right.push(role);
                        }
                        Ok(json!({"matched":true,"scope":"paired_rustc_stdlib_search_words",
                            "bazel_action":row.action,"slug_action":selected,"range":local.range,
                            "groups":groups,"members":[local.members.len(),bound.members.len()],
                            "cohort_sha256":hex::encode(cohort),"local_sha256":hex::encode(local.digest),
                            "logical_sidecar_sha256":hex::encode(evidence),
                            "raw_sha256":[hex::encode(left_words.raw_sha256),hex::encode(right_words.raw_sha256)],
                            "declarations_sha256":hex::encode(observed.declarations),"bazel_provider_body":"open"}))
                    })();
                    result["stdlib_search"]=matched.unwrap_or_else(|reason:&'static str|json!({"matched":false,"reason":reason}));
                }
                let identity = logical_artifact(paired_primary)?;
                for (roles, words) in [(&mut left, &left_words), (&mut right, &right_words)] {
                    for &(position, affix) in &words.primary_roles {
                        if wanted.env_files.is_none() && matches!(affix, "primary_out_dir" | "primary_bin_remap") { continue; }
                        roles.push(WordRole { position: usize::from(position), identity, affix });
                    }
                    roles.sort_unstable_by_key(|role| role.position);
                }
                let mut report = compare_logical_words(&left_words, &right_words, &left, &right, row.action, selected)?;
                let sample = report.as_object_mut().and_then(|row| row.remove("open_grammar")).ok_or(PAIR)?;
                result["logical_open_grammar"] = json!({"scope": "cache_rustc_open_word_grammar", "bazel_action": row.action,
                    "slug_action": selected, "sidecar_sha256": hex::encode(self.logical_evidence.ok_or(PAIR)?),
                    "raw_sha256": report["raw_sha256"], "word_counts": report["word_counts"], "open_count": report["counts"][2], "sample": sample});
                report["bazel_primary"] = json!(wanted.primary);
                report["sidecar_sha256"] = json!(hex::encode(self.logical_evidence.ok_or("rustc_logical_word_custody")?));
                Ok(report)
            })();
            result["logical_words"] = logical.unwrap_or_else(|reason| json!({"matched": false, "reason": reason}));
        }
        Ok(result)
    }
}

pub(super) struct DirectAliasRoles {
    hash: Sha256,
    members: usize,
    branch: &'static str,
}

impl DirectAliasRoles {
    pub(super) fn new(branch: &str) -> Result<Self, &'static str> {
        let branch = match branch {
            "objects" => "objects",
            "metadata" => "metadata",
            _ => return Err(CONTRIBUTOR),
        };
        let mut hash = Sha256::new();
        hash.update(b"slug.stage103.cache-direct-alias-roles\0v1");
        hash.update([u8::from(branch == "metadata")]);
        Ok(Self { hash, members: 0, branch })
    }

    pub(super) fn record(&mut self, name: &str, role: u8, object: PackedInputRef, input: PackedInputRef) -> Result<(), &'static str> {
        if self.members == 4096 || name.is_empty() || name.len() > 4096 || role > 2 {
            return Err(CONTRIBUTOR);
        }
        self.hash.update([role]);
        self.hash.update((name.len() as u16).to_be_bytes());
        self.hash.update(name.as_bytes());
        for coordinate in [object, input] {
            let InputRef::Produced { action, output } = coordinate.unpack() else { return Err(CONTRIBUTOR); };
            self.hash.update(u16::try_from(action).map_err(|_| CONTRIBUTOR)?.to_be_bytes());
            self.hash.update(u16::try_from(output).map_err(|_| CONTRIBUTOR)?.to_be_bytes());
        }
        self.members += 1;
        Ok(())
    }

    pub(super) fn finish(mut self) -> Value {
        self.hash.update((self.members as u16).to_be_bytes());
        json!({"members":self.members, "branch":self.branch, "sha256":hex::encode(self.hash.finalize())})
    }
}

#[allow(clippy::too_many_arguments)]
fn compare_contributors(
    evaluation: &BuildCommandEvaluation, bazel: &EdgeGraph, slug: &EdgeGraph, counterparts: &[usize],
    bazel_action: usize, slug_action: usize, declarations: [u8; 32], _left: &LogicalWords, right: &LogicalWords,
    rows: &ContributorRows, bound: &BoundContributors, local: &RustcCallRangeObservation,
) -> Result<([[usize; 2]; 2], [u8; 32], Value), &'static str> {
    if local.logical_sha256.as_ref().ok_or(CONTRIBUTOR)?.as_ref().map_err(|_| CONTRIBUTOR)? != &right.raw_sha256
        || local.report["status"].as_str() != Some("observed")
    { return Err(CONTRIBUTOR) }
    let mut ranges = [[0, 0]; 2];
    for (index, name) in ["extern", "dirname"].into_iter().enumerate() {
        let proof = &local.report[name];
        if proof["status"].as_str() != Some("observed") || proof["action"].as_u64() != Some(slug_action as u64)
            || proof["declarations_sha256"].as_str() != Some(hex::encode(declarations).as_str())
            || !proof["retained_cache_mapper"]["sha256"].is_string() { return Err(CONTRIBUTOR) }
        let [a,b] = proof["argv_range"].as_array().ok_or(CONTRIBUTOR)?.as_slice() else { return Err(CONTRIBUTOR) };
        let start = positive(a)? as usize;
        let end = positive(b)? as usize;
        if start >= end || end > right.hashes.len() || end-start != rows.ranges[index][1]-rows.ranges[index][0] {
            return Err(CONTRIBUTOR);
        }
        ranges[index] = [start,end];
    }
    if ranges[0][1] != ranges[1][0] { return Err(CONTRIBUTOR) }
    if slug.actions.len() > super::inventory::MAX_ACTIONS { return Err(CONTRIBUTOR); }
    let mut actions = Vec::new();
    actions.try_reserve_exact(slug.actions.len()).map_err(|_| CONTRIBUTOR)?;
    for action in evaluation.analyses().flat_map(|node| node.actions()) {
        if actions.len() == slug.actions.len() { return Err(CONTRIBUTOR); }
        actions.push(action);
    }
    if actions.len() != slug.actions.len() || actions.len() > super::inventory::MAX_ACTIONS { return Err(CONTRIBUTOR); }
    let translate = |input: PackedInputRef, required: bool| -> Result<[u16; 2], &'static str> {
        let InputRef::Produced { action, output } = input.unpack() else { return Err(CONTRIBUTOR) };
        let producer = *counterparts.get(action).ok_or(CONTRIBUTOR)?;
        let left = bazel.actions.get(action).ok_or(CONTRIBUTOR)?;
        let Some(OutputPath::Bin(path)) = left.outputs.get(output) else { return Err(CONTRIBUTOR) };
        let declaration = actions.get(producer).ok_or(CONTRIBUTOR)?;
        if !matches!(left.family.as_str(), "Rustc" | "RustcMetadata") || !declaration.spawn_spec().is_some_and(|spawn| spawn.mnemonic() == left.family.as_str()) {
            return Err(CONTRIBUTOR);
        }
        let mut matches = declaration.outputs().iter().enumerate().filter(|(_, output)| output.kind() == ActionOutputKind::File && output.root_relative_path() == path.as_str());
        let (raw, file) = matches.next().ok_or(CONTRIBUTOR)?;
        if matches.next().is_some() { return Err(CONTRIBUTOR); }
        let paired = pair_output(bazel, slug, counterparts, input, &ArtifactSlot { producer, output: file })?;
        if required && (!has_input(bazel,bazel_action,input) || !has_input(slug,slug_action,paired)) { return Err(CONTRIBUTOR); }
        Ok([u16::try_from(producer).map_err(|_| CONTRIBUTOR)?, u16::try_from(raw).map_err(|_| CONTRIBUTOR)?])
    };
    let mut translated = Vec::new();
    translated.try_reserve_exact(rows.externs.len()).map_err(|_| CONTRIBUTOR)?;
    let mut direct_alias_roles = DirectAliasRoles::new(
        local.report["extern"]["contributor_projection"]["branch"].as_str().ok_or(CONTRIBUTOR)?
    )?;
    for (row, &(object,input)) in rows.externs.iter().zip(&bound.externs) {
        let InputRef::Produced { action: object_action, .. } = object.unpack() else { return Err(CONTRIBUTOR) };
        let InputRef::Produced { action: input_action, .. } = input.unpack() else { return Err(CONTRIBUTOR) };
        let source = &bazel.actions[object_action];
        let selected = &bazel.actions[input_action];
        if source.owner_id != selected.owner_id || source.config_id != selected.config_id || source.family != "Rustc"
            || !match row.role { 0 => object == input, 1 => object != input && object_action == input_action && selected.family == "Rustc", 2 => object_action != input_action && selected.family == "RustcMetadata", _ => false } {
            return Err(CONTRIBUTOR);
        }
        if row.alias { direct_alias_roles.record(&row.name, row.role, object, input)?; }
        translated.push(CacheExternContributor { alias: row.alias, name: &row.name,
            object: translate(object, row.role == 0)?, selected: translate(input, true)?, role: row.role, group: row.group });
    }
    let mut cohort = Sha256::new();
    cohort.update(b"slug.stage103.cache-rustc-paired-contributors\0v1");
    cohort.update((translated.len() as u16).to_be_bytes());
    for row in &translated {
        cohort.update([u8::from(row.alias), row.role]);
        cohort.update((row.name.len() as u16).to_be_bytes());
        cohort.update(row.name.as_bytes());
        for field in row.object.into_iter().chain(row.selected) {
            cohort.update(field.to_be_bytes());
        }
        cohort.update(row.group.to_be_bytes());
    }
    if translated.len() != rows.externs.len() || bound.externs.len() != rows.externs.len()
        || !cache_extern_contributors_match(&local.report["extern"], rows.externs.len(), translated) { return Err(CONTRIBUTOR); }
    let stream = local.contributors.as_ref().map_err(|_| CONTRIBUTOR)?;
    let count = rows.dirnames.len();
    if count != bound.dirnames.len() || stream.len() != 12 + 6*count || !stream.starts_with(b"SLUGDS\x01\0")
        || u16::from_be_bytes(stream[8..10].try_into().unwrap()) as usize != count
        || u16::from_be_bytes(stream[10..12].try_into().unwrap()) as usize != ranges[1][1]-ranges[1][0] { return Err(CONTRIBUTOR); }
    cohort.update((count as u16).to_be_bytes());
    cohort.update(((ranges[1][1] - ranges[1][0]) as u16).to_be_bytes());
    for ((&(_, group), &input), actual) in rows.dirnames.iter().zip(&bound.dirnames).zip(stream[12..].chunks_exact(6)) {
        let InputRef::Produced { action, .. } = input.unpack() else { return Err(CONTRIBUTOR) };
        if bazel.actions[action].family != "Rustc" { return Err(CONTRIBUTOR); }
        let [producer, raw] = translate(input, true)?;
        if actual[..2] != producer.to_be_bytes() || actual[2..4] != raw.to_be_bytes() || actual[4..] != group.to_be_bytes() { return Err(CONTRIBUTOR); }
        cohort.update(producer.to_be_bytes());
        cohort.update(raw.to_be_bytes());
        cohort.update(group.to_be_bytes());
    }
    Ok((ranges, cohort.finalize().into(), direct_alias_roles.finish()))
}

fn compare_stdlib_search(
    bazel: &EdgeGraph,
    slug: &EdgeGraph,
    counterparts: &[usize],
    bazel_action: usize,
    slug_action: usize,
    (left_donor, right_donor): (PackedInputRef, PackedInputRef),
    bound: &BoundStdlibSearch,
    local: &StdlibSearchObservation<'_>,
) -> Result<([u8; 32], usize), &'static str> {
    let mut work = crate::runtime::aquery_receipt::RUSTC_FILE_ROLE_VISITS;
    compare_stdlib_search_metered(
        &mut work,
        bazel,
        slug,
        counterparts,
        bazel_action,
        slug_action,
        (left_donor, right_donor),
        bound,
        local,
    )
}

// Symlink producers commonly occupy a dense run in one consumer's sorted
// generated inputs, even when the observed File order is different.
struct StdlibMembership<'a> {
    inputs: &'a [PackedInputRef],
    last: Option<(usize, usize)>,
}

impl<'a> StdlibMembership<'a> {
    fn new(inputs: &'a [PackedInputRef]) -> Self {
        Self { inputs, last: None }
    }

    fn require(&mut self, input: PackedInputRef, work: &mut usize) -> Result<(), &'static str> {
        use std::cmp::Ordering;

        let InputRef::Produced { action, .. } = input.unpack() else {
            return Err(STDLIB_SEARCH);
        };
        let mut hint = self
            .last
            .and_then(|(previous, index)| {
                if action >= previous {
                    index.checked_add(action - previous)
                } else {
                    index.checked_sub(previous - action)
                }
            })
            .filter(|&index| index < self.inputs.len());
        let mut low = 0;
        let mut high = self.inputs.len();
        while low < high {
            // Treat the hint as the first binary-search pivot only. A miss
            // still narrows the range by the full producer/output coordinate.
            let index = hint.take().unwrap_or_else(|| low + (high - low) / 2);
            stdlib_debit(work, 1)?;
            match self.inputs[index].cmp(&input) {
                Ordering::Less => low = index + 1,
                Ordering::Greater => high = index,
                Ordering::Equal => {
                    self.last = Some((action, index));
                    return Ok(());
                }
            }
        }
        Err(STDLIB_SEARCH)
    }
}

pub(super) fn compare_stdlib_search_metered(
    work: &mut usize,
    bazel: &EdgeGraph,
    slug: &EdgeGraph,
    counterparts: &[usize],
    bazel_action: usize,
    slug_action: usize,
    (left_donor, right_donor): (PackedInputRef, PackedInputRef),
    bound: &BoundStdlibSearch,
    local: &StdlibSearchObservation<'_>,
) -> Result<([u8; 32], usize), &'static str> {
    if bound.range != local.range
        || local.range[0] >= local.range[1]
        || local.range[1] > MAX_WORDS
        || (local.range[1] - local.range[0]) % 2 != 0
        || bound.members.is_empty()
        || local.members.is_empty()
        || local.members.len() > MAX_STDLIB_FILES
        || bound.members.len() > MAX_STDLIB_FILES
    {
        return Err(STDLIB_SEARCH);
    }
    let groups = (local.range[1] - local.range[0]) / 2;
    let InputRef::Produced {
        action: left_anchor,
        ..
    } = left_donor.unpack()
    else {
        return Err(STDLIB_SEARCH);
    };
    let InputRef::Produced {
        action: right_anchor,
        ..
    } = right_donor.unpack()
    else {
        return Err(STDLIB_SEARCH);
    };
    let same_toolchain = |graph: &EdgeGraph, anchor: usize, action: usize| {
        graph
            .actions
            .get(anchor)
            .zip(graph.actions.get(action))
            .is_some_and(|(anchor, action)| {
                anchor.family == "FileWrite"
                    && action.family == "Symlink"
                    && anchor.owner_id == action.owner_id
                    && anchor.config_id == action.config_id
            })
    };
    // A bucket only selects candidates. Keep every bound row, including
    // duplicate keys, so a second exact match still refuses the group.
    let mut buckets = StdlibBuckets::new(work)?;
    stdlib_debit(work, MAX_STDLIB_FILES.div_ceil(64))?;
    let mut covered = [false; MAX_STDLIB_FILES];
    for (index, &(at, input)) in bound.members.iter().enumerate() {
        // Pay for the member, producer translation and bucket insertion.
        stdlib_debit(work, 3)?;
        let InputRef::Produced { action, .. } = input.unpack() else {
            return Err(STDLIB_SEARCH);
        };
        let producer = *counterparts.get(action).ok_or(STDLIB_SEARCH)?;
        buckets.insert(StdlibBuckets::bucket(at, producer), index);
    }
    let mut digest = Sha256::new();
    digest.update(b"slug.stage103.rustc-stdlib-observable-group-pair\0v1");
    digest.update(local.digest);
    for value in [
        left_anchor,
        right_anchor,
        local.range[0],
        local.range[1],
        local.members.len(),
        groups,
    ] {
        digest.update((value as u32).to_be_bytes());
    }
    let mut left_inputs = StdlibMembership::new(
        bazel
            .actions
            .get(bazel_action)
            .and_then(|row| row.inputs.as_deref())
            .ok_or(STDLIB_SEARCH)?,
    );
    let mut right_inputs = StdlibMembership::new(
        slug.actions
            .get(slug_action)
            .and_then(|row| row.inputs.as_deref())
            .ok_or(STDLIB_SEARCH)?,
    );
    let mut seen_groups = 0usize;
    for member in &local.members {
        let group = usize::from(member.group);
        if group >= groups || group > seen_groups {
            return Err(STDLIB_SEARCH);
        }
        if group == seen_groups {
            seen_groups += 1;
        }
        let position = local.range[0] + 2 * group + 1;
        let mut found = None;
        stdlib_debit(work, 1)?;
        let mut cursor = buckets.heads[StdlibBuckets::bucket(position, member.file.producer)];
        while let Some(index) = buckets.probe(&mut cursor, work)? {
            let (at, input) = bound.members[index];
            if at != position {
                continue;
            }
            let InputRef::Produced { action, .. } = input.unpack() else {
                return Err(STDLIB_SEARCH);
            };
            if counterparts.get(action).copied() != Some(member.file.producer) {
                continue;
            }
            // Keep the fixed pair and toolchain checks. Each membership
            // search below pays its first comparison and all later probes.
            stdlib_debit(
                work,
                2 + member.file.output.root_relative_path().len().div_ceil(64),
            )?;
            let paired = pair_output(bazel, slug, counterparts, input, &member.file)
                .map_err(|_| STDLIB_SEARCH)?;
            if !same_toolchain(bazel, left_anchor, action)
                || !same_toolchain(slug, right_anchor, member.file.producer)
            {
                return Err(STDLIB_SEARCH);
            }
            left_inputs.require(input, work)?;
            right_inputs.require(paired, work)?;
            if found.replace((index, paired)).is_some() {
                return Err(STDLIB_SEARCH);
            }
        }
        let (index, paired) = found.ok_or(STDLIB_SEARCH)?;
        covered[index] = true;
        let InputRef::Produced { action, output } = paired.unpack() else {
            return Err(STDLIB_SEARCH);
        };
        digest.update((action as u32).to_be_bytes());
        digest.update((output as u32).to_be_bytes());
        digest.update(member.group.to_be_bytes());
    }
    stdlib_debit(work, bound.members.len())?;
    if seen_groups != groups || covered[..bound.members.len()].contains(&false) {
        return Err(STDLIB_SEARCH);
    }
    Ok((digest.finalize().into(), groups))
}

#[test]
fn stdlib_membership_pays_each_exact_probe_in_observed_order() {
    let input = |action, output| InputRef::Produced { action, output }.pack().unwrap();
    let dense: Vec<_> = (100..136).map(|action| input(action, 0)).collect();
    // The first pivot hits the middle. Each later jump in either direction,
    // including a repeat, still has to pay for its exact comparison.
    let visit = |mut work: usize| {
        let mut membership = StdlibMembership::new(&dense);
        membership.require(dense[18], &mut work)?;
        for i in 0..18 {
            membership.require(dense[i], &mut work)?;
            membership.require(dense[35 - i], &mut work)?;
        }
        membership.require(dense[18], &mut work)?;
        Ok::<_, &'static str>(work)
    };
    assert_eq!(visit(38), Ok(0));
    assert_eq!(visit(37), Err(STDLIB_SEARCH));

    let sparse = [
        input(2, 0),
        input(2, 1),
        input(5, 0),
        input(8, 0),
        input(9, 0),
        input(15, 0),
        input(16, 1),
    ];
    // From producer 8 the hint for 5 lands on producer 2. The fallback
    // visits 9 and then 5, without probing 2 twice.
    let visit = |mut work: usize| {
        let mut membership = StdlibMembership::new(&sparse);
        membership.require(input(8, 0), &mut work)?;
        membership.require(input(5, 0), &mut work)?;
        Ok::<_, &'static str>(work)
    };
    assert_eq!(visit(4), Ok(0));
    assert_eq!(visit(3), Err(STDLIB_SEARCH));

    let mut membership = StdlibMembership::new(&sparse);
    for action in [16, 2, 8, 2, 1, 17, 15, 9, 3, 5] {
        for slot in [1, 0, 0, 2] {
            let file = input(action, slot);
            assert_eq!(
                membership.require(file, &mut 4).is_ok(),
                sparse.contains(&file)
            );
        }
    }
    assert_eq!(
        membership.require(InputRef::StableStatus.pack().unwrap(), &mut 4),
        Err(STDLIB_SEARCH)
    );
    assert_eq!(
        StdlibMembership::new(&[]).require(input(2, 0), &mut 1),
        Err(STDLIB_SEARCH)
    );
}

#[cfg(test)]
fn check_paired_stdlib_search_groups() {
    use crate::runtime::aquery_receipt::rustc_wrapper::StdlibSearchMember;
    use super::{edges::EdgeAction,inventory::ConfigurationRole};
    use slug_build_api_v2::{ActionOutput,ActionOutputKind};
    let root=crate::runtime::configured_output::test_root();
    let outputs=["lib.rlib","toolchain/rust.sysroot","toolchain/lib/a/one.rlib","toolchain/lib/b/two.rlib","toolchain/lib/a/three.rlib"]
        .map(|path|ActionOutput::new(root.clone(),path,ActionOutputKind::File));
    let input=|action|InputRef::Produced {action,output:0}.pack().unwrap();
    let graph=|| {
        let mut inputs=vec![input(2),input(3),input(4)];inputs.sort_unstable();
        EdgeGraph {actions:outputs.iter().enumerate().map(|(action,output)|EdgeAction {
            owner:(if action==0 {"@@//:crate"} else {"@@//:toolchain"}).into(),
            owner_id:usize::from(action!=0),config_id:1,role:ConfigurationRole::Target,
            family:(if action==0 {"Rustc"} else if action==1 {"FileWrite"} else {"Symlink"}).into(),
            outputs:vec![OutputPath::Bin(output.root_relative_path().into())],solib_portable_output:None,
            inputs:Some(if action==0 {inputs.clone().into_boxed_slice()} else {Box::default()}),
            source_inputs:Box::default(),source_symlink:None,repeated:0,
        }).collect(),source_paths:Vec::new(),source_visits:0}
    };
    let words=|argv:&[&str]|LogicalWords::capture(&argv.iter().map(|word|(*word).to_owned()).collect::<Vec<_>>(),Vec::new()).unwrap();
    let argv=["rustc","root.rs","-L","bazel-out/opt/bin/toolchain/lib/a","-L","bazel-out/opt/bin/toolchain/lib/b"];
    let hashes=[argv[3],argv[5]].map(|path|<[u8;32]>::from(Sha256::digest(path.as_bytes())));
    let bound=|argv:&[&str],rows:&[(usize,usize)]|bind_stdlib_search_words(&words(argv),1,|work,record| {
        for &(action,group) in rows {record(input(action),hashes[group],work)?;} Ok(())
    });
    let candidate=bound(&argv,&[(4,0),(2,0),(3,1)]).unwrap();
    let member=|action:usize,group|StdlibSearchMember {group,file:ArtifactSlot {producer:action,output:&outputs[action]}};
    let local=StdlibSearchObservation {range:[2,6],members:vec![member(2,0),member(3,1),member(4,0)],digest:[1;32]};
    let compare=|bazel:&EdgeGraph,slug:&EdgeGraph,bound:&BoundStdlibSearch,local:&StdlibSearchObservation<'_>|
        compare_stdlib_search(bazel,slug,&[0,1,2,3,4],0,0,(input(1),input(1)),bound,local);
    let exact=compare(&graph(),&graph(),&candidate,&local).unwrap();
    assert_eq!(exact.1,2);
    let alternate=bound(&argv,&[(3,1),(2,0),(4,0)]).unwrap();
    assert_eq!(compare(&graph(),&graph(),&alternate,&local),Ok(exact));
    // Visit the last directory first. Producers 130 and 2 collide, but
    // only another occurrence of the same full coordinate is a duplicate.
    let bind = |work: &mut usize| bind_stdlib_search_words_metered(
        work, &words(&argv), 1, |work, record| {
            for (action, group) in [(3, 1), (130, 0), (2, 0)] {
                record(input(action), hashes[group], work)?;
            }
            Ok(())
        },
    );
    // Word scan, scratch, three position scans and insertions, one
    // collision and two positions checked for contiguous coverage.
    let cost = 6 + 6 + 3 * (2 + 3) + 1 + 2;
    let mut left = cost;
    let indexed = bind(&mut left).unwrap();
    assert_eq!((indexed.range, indexed.members.len(), left), ([2, 6], 3, 0));
    assert!(bind(&mut (cost - 1)).is_err());
    assert!(bound(&argv, &[(130, 0), (2, 0), (130, 0)]).is_err());
    // A 36-member directory fits the same linear budget in reverse order.
    let mut left = 4 + 6 + 36 * (1 + 3) + 1;
    let dense = bind_stdlib_search_words_metered(&mut left, &words(&argv[..4]), 1, |work, record| {
        for action in (2..38).rev() {
            record(input(action), hashes[0], work)?;
        }
        Ok(())
    }).unwrap();
    assert_eq!((dense.range, dense.members.len(), left), ([2, 4], 36, 0));
    let hole = ["rustc", "root.rs", "-L", argv[3], "-L", "unrelated", "-L", argv[5]];
    assert!(bound(&hole, &[(3, 1), (2, 0)]).is_err());
    let flank = ["rustc", "root.rs", "-L", "other", "-L", argv[3], "-L", argv[5], "-L", "other"];
    assert_eq!(bound(&flank, &[(3, 1), (2, 0)]).unwrap().range, [4, 8]);
    let missing=bound(&argv,&[(2,0),(3,1)]).unwrap();
    assert!(compare(&graph(),&graph(),&missing,&local).is_err());
    let extra_local=StdlibSearchObservation {range:[2,6],members:vec![member(2,0),member(3,1)],digest:[1;32]};
    assert!(compare(&graph(),&graph(),&candidate,&extra_local).is_err());
    let reordered=StdlibSearchObservation {range:[2,6],members:vec![member(3,1),member(2,0),member(4,0)],digest:[1;32]};
    assert!(compare(&graph(),&graph(),&candidate,&reordered).is_err());
    let mut foreign=graph();foreign.actions[3].config_id=2;
    assert!(compare(&graph(),&foreign,&candidate,&local).is_err());
    let mut absent=graph();absent.actions[0].inputs=Some(vec![input(2),input(4)].into_boxed_slice());
    assert!(compare(&absent,&graph(),&candidate,&local).is_err());
    assert!(compare(&graph(),&absent,&candidate,&local).is_err());
    let mut duplicate = BoundStdlibSearch { range: candidate.range, members: candidate.members.clone() };
    duplicate.members.push(candidate.members[0]);
    assert!(compare(&graph(), &graph(), &duplicate, &local).is_err());

    // Even two individually pairable outputs are ambiguous at the same
    // position when they have one producer.
    let second = InputRef::Produced { action: 2, output: 1 }.pack().unwrap();
    let mut multiple = graph();
    multiple.actions[2].outputs.push(OutputPath::Bin(outputs[4].root_relative_path().into()));
    multiple.actions[0].inputs = Some(vec![input(2), second, input(3)].into_boxed_slice());
    let ambiguous = BoundStdlibSearch {
        range: candidate.range,
        members: vec![(3, input(2)), (3, second), (5, input(3))],
    };
    let mut replay = StdlibSearchObservation {
        range: local.range,
        members: vec![member(2, 0), member(3, 1), member(4, 0)],
        digest: local.digest,
    };
    replay.members[2].file.producer = 2;
    assert!(compare(&multiple, &multiple, &ambiguous, &replay).is_err());

    // Swapping the two graphs' producer ordinals collides (3, 4) and
    // (5, 2). A repeated local member must still contribute to the digest.
    let translated = [0, 1, 3, 2, 4];
    let bazel = graph();
    let mut slug = graph();
    slug.actions.swap(2, 3);
    replay.members = vec![member(2, 0), member(3, 1), member(4, 0), member(2, 0)];
    for row in &mut replay.members {
        row.file.producer = translated[row.file.producer];
    }
    let metered = |work: &mut usize| compare_stdlib_search_metered(
        work, &bazel, &slug, &translated, 0, 0, (input(1), input(1)), &candidate, &replay,
    );
    let mut expected = Sha256::new();
    expected.update(b"slug.stage103.rustc-stdlib-observable-group-pair\0v1");
    expected.update(local.digest);
    for value in [1u32, 1, 2, 6, 4, 2] {
        expected.update(value.to_be_bytes());
    }
    for (producer, group) in [(3u32, 0u16), (2, 1), (4, 0), (3, 0)] {
        expected.update(producer.to_be_bytes());
        expected.update(0u32.to_be_bytes());
        expected.update(group.to_be_bytes());
    }
    // Scratch, three insertions, four buckets, six probes, four pairs.
    // The two initial membership searches take two and one comparisons,
    // then all six hints hit. Finish with three coverage checks.
    let paid = 6 + 3 * 3 + 4 + 6 + 4 * 3 + (2 + 1 + 6) + 3;
    let mut work = paid;
    assert_eq!(metered(&mut work), Ok((expected.finalize().into(), 2)));
    assert_eq!(work, 0);
    assert_eq!(metered(&mut (paid - 1)), Err(STDLIB_SEARCH));
    let mut repeated=argv.to_vec();repeated.extend(["-L",argv[3]]);
    assert!(bound(&repeated,&[(2,0),(3,1),(4,0)]).is_err());
    assert!(bound(&argv,&[(2,0),(2,0),(3,1)]).is_err());
    let changed=["rustc","root.rs","-L","foreign/a","-L",argv[5]];
    assert!(compare(&graph(),&graph(),&bound(&changed,&[(2,0),(3,1),(4,0)]).unwrap(),&local).is_err());
}

pub(super) fn logical_artifact(input: PackedInputRef) -> Result<WordIdentity<'static>, &'static str> {
    match input.unpack() {
        InputRef::Produced { action, output } => Ok(WordIdentity::Artifact(FieldArtifactId::Produced { action, output })),
        _ => Err(PAIR),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum WordIdentity<'a> {
    Artifact(FieldArtifactId<'a>),
    Group { cohort: [u8; 32], group: u16 },
    Unpaired,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct WordRole<'a> {
    pub(super) position: usize,
    pub(super) identity: WordIdentity<'a>,
    pub(super) affix: &'a str,
}

fn compare_logical_words(
    left: &LogicalWords, right: &LogicalWords, left_roles: &[WordRole<'_>], right_roles: &[WordRole<'_>],
    bazel_action: usize, slug_action: usize,
) -> Result<Value, &'static str> {
    let comparison = compare_ordered_words(left, right, left_roles, right_roles)?;
    let LogicalComparison { counts, first, sample, .. } = comparison;
    Ok(json!({
        "matched": counts[2] == 0, "scope": "cache_rustc_logical_words",
        "bazel_action": bazel_action, "slug_action": slug_action,
        "word_counts": [left.hashes.len(), right.hashes.len()], "counts": counts,
        "first_open": first,
        "open_grammar": sample,
        "raw_sha256": [hex::encode(left.raw_sha256), hex::encode(right.raw_sha256)],
        "normalized_sha256": (counts[2] == 0).then(|| hex::encode(comparison.digest)),
    }))
}

pub(super) struct LogicalComparison {
    pub(super) counts: [usize; 3],
    pub(super) first: Option<(usize, &'static str)>,
    pub(super) sample: Vec<(usize, &'static str, &'static str)>,
    pub(super) digest: [u8; 32],
}

pub(super) fn compare_ordered_words(
    left: &LogicalWords,
    right: &LogicalWords,
    left_roles: &[WordRole<'_>],
    right_roles: &[WordRole<'_>],
) -> Result<LogicalComparison, &'static str> {
    const INVALID: &str = "rustc_logical_word_role_order";
    for (words, roles) in [(left, left_roles), (right, right_roles)] {
        if words.hashes.is_empty()
            || words.hashes.len() > MAX_WORDS
            || roles.len() > MAX_WORDS
            || roles.iter().any(|role| role.position >= words.hashes.len())
            || roles
                .windows(2)
                .any(|pair| pair[0].position >= pair[1].position)
        {
            return Err(INVALID);
        }
    }
    let mut cursors = [0, 0];
    let mut counts = [0usize; 3]; // raw exact, normalized role, open
    let mut first = None;
    let mut sample = Vec::new();
    let mut normalized = Sha256::new();
    normalized.update(b"slug.stage103.normalized-logical-argv\0v1");
    for position in 0..left.hashes.len().max(right.hashes.len()) {
        let mut roles = [None, None];
        for (index, side) in [left_roles, right_roles].into_iter().enumerate() {
            if let Some(role) = side
                .get(cursors[index])
                .filter(|role| role.position == position)
            {
                roles[index] = Some(*role);
                cursors[index] += 1;
            }
        }
        let reason = match (left.hashes.get(position), right.hashes.get(position), roles) {
            (Some(a), Some(b), [None, None]) if a == b => {
                counts[0] += 1;
                normalized.update([0]);
                normalized.update(a);
                None
            }
            (Some(_), Some(_), [Some(a), Some(b)])
                if a == b && a.identity != WordIdentity::Unpaired =>
            {
                counts[1] += 1;
                normalized.update([1]);
                normalized.update((a.affix.len() as u32).to_be_bytes());
                normalized.update(a.affix.as_bytes());
                match a.identity {
                    WordIdentity::Artifact(FieldArtifactId::Produced { action, output }) => {
                        normalized.update([0]);
                        normalized.update((action as u32).to_be_bytes());
                        normalized.update((output as u32).to_be_bytes());
                    }
                    WordIdentity::Artifact(FieldArtifactId::Source(path)) => {
                        normalized.update([1]);
                        normalized.update((path.len() as u32).to_be_bytes());
                        normalized.update(path.as_bytes());
                    }
                    WordIdentity::Unpaired => return Err(INVALID),
                    WordIdentity::Group { cohort, group } => {
                        normalized.update([2]);
                        normalized.update(cohort);
                        normalized.update(group.to_be_bytes());
                    }
                }
                None
            }
            (Some(_), Some(_), [None, None]) => Some("unmodeled_word_difference"),
            (Some(_), Some(_), _) => Some("role_position_or_identity"),
            _ => Some("word_count"),
        };
        if let Some(reason) = reason {
            counts[2] += 1;
            first.get_or_insert((position, reason));
            if sample.len() < 8 {
                let grammar = right
                    .grammar
                    .as_ref()
                    .and_then(|words| words.get(position))
                    .map_or("unavailable", |&code| {
                        crate::runtime::aquery_receipt::rustc_wrapper::word_grammar_name(code)
                    });
                sample.push((position, reason, grammar));
            }
        }
    }
    Ok(LogicalComparison {
        counts,
        first,
        sample,
        digest: normalized.finalize().into(),
    })
}

#[test]
fn logical_word_pair_only_normalizes_authenticated_ordered_artifacts() {
    crate::runtime::aquery_receipt::rustc_wrapper::check_logical_stdlib_grammar_names_only_exact_observed_call_range();
    check_paired_stdlib_search_groups();
    let make = |values: &[&str]| LogicalWords::capture(&values.iter().map(|word| (*word).to_owned()).collect::<Vec<_>>(), Vec::new()).unwrap();
    let left = make(&["--arg-file", "left/file", "--target=x", "--arg-file", "left/file"]);
    let right = make(&["--arg-file", "right/file", "--target=x", "--arg-file", "right/file"]);
    let identity = WordIdentity::Artifact(FieldArtifactId::Produced { action: 3, output: 1 });
    let roles = [WordRole { position: 1, identity, affix: "--arg-file" }, WordRole { position: 4, identity, affix: "--arg-file" }];
    let compared = compare_logical_words(&left, &right, &roles, &roles, 0, 2).unwrap();
    assert_eq!(compared["matched"], true);
    assert_eq!(compared["counts"], json!([3, 2, 0]));
    assert_ne!(compared["raw_sha256"][0], compared["raw_sha256"][1]);
    assert!(compared["normalized_sha256"].is_string());
    let mut foreign = roles;
    foreign[1].identity = WordIdentity::Artifact(FieldArtifactId::Produced { action: 4, output: 1 });
    let refused = compare_logical_words(&left, &right, &roles, &foreign, 0, 2).unwrap();
    assert_eq!(refused["first_open"], json!([4, "role_position_or_identity"]));
    assert_eq!(refused["normalized_sha256"], Value::Null);
    assert_eq!(refused["open_grammar"], json!([[4, "role_position_or_identity", "path_word"]]));
    let other = make(&["--emit=metadata=path", "--codegen=metadata=x", "--codegen=linker=y"]);
    let different = make(&["--emit=metadata=foreign", "--codegen=metadata=z", "--codegen=linker=w"]);
    let open = compare_logical_words(&other, &different, &[], &[], 0, 2).unwrap();
    assert_eq!(open["open_grammar"], json!([[0,"unmodeled_word_difference","emit"],[1,"unmodeled_word_difference","codegen_metadata"],[2,"unmodeled_word_difference","codegen_linker"]]));
    assert_eq!(compare_logical_words(&left, &right, &[], &[], 0, 2).unwrap()["first_open"], json!([1, "unmodeled_word_difference"]));
    let short = make(&["--arg-file", "right/file", "--target=x"]);
    assert_eq!(compare_logical_words(&left, &short, &roles, &roles[..1], 0, 2).unwrap()["first_open"], json!([3, "word_count"]));
    assert!(compare_logical_words(&left, &right, &roles, &[roles[1], roles[0]], 0, 2).is_err());
    let unpaired = [WordRole { position: 1, identity: WordIdentity::Unpaired, affix: "--env-file" }];
    assert_eq!(compare_logical_words(&left, &left, &unpaired, &unpaired, 0, 2).unwrap()["first_open"], json!([1, "role_position_or_identity"]));
}

pub(super) fn has_input(graph: &EdgeGraph, action: usize, input: PackedInputRef) -> bool {
    graph.actions.get(action).and_then(|row| row.inputs.as_ref())
        .is_some_and(|inputs| inputs.binary_search(&input).is_ok())
}

pub(super) fn pair_output(
    bazel: &EdgeGraph, slug: &EdgeGraph, counterparts: &[usize],
    left: PackedInputRef, right: &ArtifactSlot<'_>,
) -> Result<PackedInputRef, &'static str> {
    let InputRef::Produced { action, output } = left.unpack() else { return Err(PAIR) };
    if counterparts.get(action).copied() != Some(right.producer) {
        return Err(PAIR);
    }
    let path = right.output.root_relative_path();
    if !matches!(bazel.actions.get(action).and_then(|row| row.outputs.get(output)),
        Some(OutputPath::Bin(left)) if left == path)
    {
        return Err(PAIR);
    }
    // Exact raw declaration File identity was already admitted by the renderer
    // observer. This only translates its output to release inventory order.
    let output = slug.actions.get(right.producer).ok_or(PAIR)?.outputs.binary_search_by(|entry| {
        match entry {
            OutputPath::Bin(value) => value.as_str().cmp(path),
            OutputPath::Other(_) => std::cmp::Ordering::Greater,
        }
    }).map_err(|_| PAIR)?;
    InputRef::Produced { action: right.producer, output }.pack()
}

#[test]
fn tree_substitution_requires_both_exact_words_and_role() {
    let input = InputRef::Produced { action: 2, output: 1 }.pack().unwrap();
    let argv = ["wrapper", "--out-dir", "tree", "--subst", "tree=tree", "--", "rustc", "root.rs"].map(str::to_owned);
    let wanted = BazelWanted { primary: 1, key: String::new(), configuration: String::new(), argv_sha256: String::new(),
        logical_words: Some(LogicalWords::capture(&argv, Vec::new()).unwrap()), env_files: None,
        tree_roles: Some(vec![(2, TreeRole::OutDir, 7), (4, TreeRole::SubstDir, 7)]),
        contributors: None, wrapper: 3, files: Vec::new(), paths: None };
    let mut bound = wanted.resolve(0, 0, None, |_, _| Ok(input)).unwrap();
    wanted.bind_tree_roles(&mut bound, |id, role| { assert_eq!(id, 7); Ok((input, role.word_hash("tree"))) });
    assert_eq!(bound.tree_roles, [(2, TreeRole::OutDir, input), (4, TreeRole::SubstDir, input)]);
    let mut bad = wanted.resolve(0, 0, None, |_, _| Ok(input)).unwrap();
    wanted.bind_tree_roles(&mut bad, |_, _| Ok((input, Sha256::digest(b"foreign=tree").into())));
    assert!(bad.tree_roles.is_empty());
}

#[test]
fn env_file_words_preserve_repeated_occurrences_and_refuse_changed_hash() {
    let input = InputRef::Produced { action: 2, output: 1 }.pack().unwrap();
    let argv = ["wrapper", "--env-file", "env.txt", "--env-file", "env.txt", "--", "rustc", "root.rs"].map(str::to_owned);
    let wanted = BazelWanted {
        primary: 1, key: String::new(), configuration: String::new(), argv_sha256: String::new(),
        logical_words: Some(LogicalWords::capture(&argv, Vec::new()).unwrap()),
        env_files: Some(vec![(2, 7), (4, 7)]), tree_roles: None, contributors: None, wrapper: 3,
        files: Vec::new(), paths: None,
    };
    let mut bound = wanted.resolve(0, 0, None, |_, _| Ok(input)).unwrap();
    wanted.bind_env_files(&mut bound, |id| {
        assert_eq!(id, 7);
        Ok((input, Sha256::digest(b"env.txt").into()))
    });
    assert_eq!(bound.env_files, [(2, input), (4, input)]);
    let mut bound = wanted.resolve(0, 0, None, |_, _| Ok(input)).unwrap();
    wanted.bind_env_files(&mut bound, |_| Ok((input, Sha256::digest(b"foreign.txt").into())));
    assert!(bound.env_files.is_empty());
}

#[test]
fn wrapper_pair_preserves_repeated_word_slots_and_refuses_equal_path_foreign_producers() {
    use std::sync::Arc;

    use slug_build_api_v2::{ActionOutput, ActionOutputKind, DerivedArtifactRoot};
    use slug_configuration_v2::{HostPathFlavor, SlugConfiguration};
    use slug_configuration_v2::native::host::{AutoCpuToken, HostConversionInputs};

    use super::edges::EdgeAction;
    use super::inventory::ConfigurationRole;

    let host = HostConversionInputs::new(
        Some(AutoCpuToken::K8), Some(HostPathFlavor::Unix), None, Arc::from([]), Arc::from([]),
    ).unwrap();
    let root = DerivedArtifactRoot::bin(SlugConfiguration::default_target(&host).unwrap()).unwrap();
    let primary = ActionOutput::new(root.clone(), "cache.rlib", ActionOutputKind::File);
    let executable = ActionOutput::new(root.clone(), "process_wrapper", ActionOutputKind::File);
    let flags = ActionOutput::new(root.clone(), "flags.txt", ActionOutputKind::File);
    let anchor = ActionOutput::new(root, "toolchain/rust.sysroot", ActionOutputKind::File);
    let source = slug_identity_v2::CanonicalLabel::parse(SOURCE_LABEL).unwrap();
    let foreign_source = slug_identity_v2::CanonicalLabel::parse("@@//app/slug_reapi_cache_v2:src/foreign.rs").unwrap();
    let input = |producer| InputRef::Produced { action: producer, output: 0 }.pack().unwrap();
    let graph = || {
        let mut inputs = vec![input(1), input(2), input(3)];
        inputs.sort_unstable();
        EdgeGraph {
            actions: [CACHE_OWNER, WRAPPER_OWNER, "@@//:first", "@@//:foreign", "@@//:toolchain", "@@//:wrong_toolchain"].into_iter().enumerate()
                .map(|(action, owner)| {
                    let path = [&primary, &executable, &flags, &flags, &anchor, &anchor][action].root_relative_path();
                    EdgeAction {
                        owner: owner.into(), owner_id: action + 1, config_id: 1,
                        role: ConfigurationRole::Target, family: "Rustc".into(),
                        outputs: vec![OutputPath::Bin(path.into())],
                        solib_portable_output: None,
                        inputs: Some(if action == 0 { inputs.clone().into_boxed_slice() } else { Box::default() }),
                        source_inputs: if action == 0 { Box::new([0]) } else { Box::default() },
                        source_symlink: None, repeated: 0,
                    }
                }).collect(),
            source_paths: vec![SOURCE_PATH.into()], source_visits: 1,
        }
    };
    let sha = "a".repeat(64);
    let sidecar = |position: u16, source_position: Option<u16>| {
        let mut row = json!({
            "primary_artifact": 5, "wrapper_artifact": 6, "action_key": "c".repeat(64),
            "configuration_checksum": "d".repeat(64), "argv_sha256": "e".repeat(64),
            "arg_files": [[2, 9], [position, 10], [6, 9]],
        });
        if let Some(source_position) = source_position {
            row["source_root"] = json!([source_position, 11]);
            row["sysroot_donor"] = json!([26, 12, 13]);
        }
        serde_json::to_vec(&json!({
            "scope": "bazel_only", "version": if source_position.is_some() { 2 } else { 1 },
            "release_graph_sha256": sha, "selected_aquery_sha256": "b".repeat(64), "actions": [row],
        })).unwrap()
    };
    assert!(BazelCapture::read(&sidecar(3, None), Some(&sha)).is_err());
    assert!(BazelCapture::read(&sidecar(4, None), Some(&"f".repeat(64))).is_err());
    assert!(BazelCapture::read(&sidecar(4, Some(8)), Some(&sha)).is_err());
    assert!(BazelCapture::read(&sidecar(4, Some(27)), Some(&sha)).is_err());

    let compare = |file_producers: [usize; 3], path_source: &slug_identity_v2::CanonicalLabel, path_producer: Option<usize>, declared_source: Result<bool, &'static str>, bazel_bound: bool| {
        let mut capture = BazelCapture::read(&sidecar(4, path_producer.map(|_| 9)), Some(&sha)).unwrap();
        assert_eq!(capture.wants_path_roles(), path_producer.is_some());
        capture.observe(5, |request| request.resolve(0, 0, request.paths.as_ref().map(|paths| {
            assert_eq!([paths.source, paths.donor, paths.compiler], [11, 12, 13]);
            bazel_bound.then_some(BazelBoundPathRoles {
                positions: paths.positions, source: 0, donor: input(4), compiler: None,
            }).ok_or("rustc_wrapper_bazel_role")
        }), |id, executable| {
            assert_eq!(id == 6, executable);
            Ok(input(match id { 6 => 1, 9 => 2, 10 => 3, _ => unreachable!() }))
        }));
        let mut slug = graph();
        if declared_source == Ok(false) {
            slug.actions[0].source_inputs = Box::default();
        }
        capture.compare(&graph(), &slug, &[0, 1, 2, 3, 4, 5], Observation {
            declarations: [42; 32],
            primary: ArtifactSlot { producer: 0, output: &primary },
            wrapper: ArtifactSlot { producer: 1, output: &executable },
            files: file_producers.into_iter().map(|producer| ArtifactSlot { producer, output: &flags }).collect(),
            range: 1..7,
            logical_words: None,
            env_files: Vec::new(),
            tree_roles: Vec::new(), stdlib_search:None,
            paths: path_producer.map(|producer| declared_source.map(|_| crate::runtime::aquery_receipt::rustc_wrapper::PathRoles {
                source: path_source,
                source_position: 11,
                donor: ArtifactSlot { producer, output: &anchor },
                donor_position: 29,
                donor_digest: [12; 32],
                compiler: None,
                parameter_link: Some(crate::runtime::aquery_receipt::rustc_wrapper::ParameterExecutionLink {
                    configuration: format!("slugcfg-v2:{}", "a".repeat(64)),
                    parameter: slug_build_api_v2::actions::ForcedMultilineParamCommitment {
                        primary: primary.path().to_owned(),
                        path: format!("{}-0.params", primary.path()),
                        argument: 8, digest: format!("{}/100", "b".repeat(64)),
                        lines: 10, argv_sha256: "c".repeat(64),
                    },
                }),
            })),
        })
    };
    assert_eq!(compare([2, 3, 2], &source, None, Ok(true), true).unwrap()["operands"], 3);
    assert_eq!(compare([2, 2, 3], &source, None, Ok(true), true), Err(PAIR));
    let result = compare([2, 3, 2], &source, Some(4), Ok(true), true).unwrap();
    assert_eq!(result["path_roles"]["source_positions"], json!([9, 11]));
    assert_eq!(result["path_roles"]["sysroot_positions"], json!([26, 29]));
    assert_eq!(result["path_roles"]["slug_donor"], json!([4, 0]));
    let link = &result["parameter_execution_link"];
    assert_eq!(link["matched"], true);
    assert_eq!(link["declarations_sha256"], hex::encode([42; 32]));
    assert_eq!(link["argument"], 8);
    assert_eq!(link["primary"], primary.path());
    assert_eq!(link["sidecar_sha256"].as_str().unwrap().len(), 64);
    assert!(compare([2, 3, 2], &source, None, Ok(true), true).unwrap()["parameter_execution_link"].is_null());
    for (source, producer, declared, bazel_bound, reason) in [
        (&source, 5, Ok(true), true, PAIR),
        (&source, 4, Ok(false), true, "rustc_wrapper_source_pair"),
        (&foreign_source, 4, Ok(true), true, "rustc_wrapper_source_pair"),
        (&source, 4, Ok(true), false, "rustc_wrapper_bazel_role"),
        (&source, 4, Err("rustc_cache_crate_root_missing_declared_source"), true,
            "rustc_cache_crate_root_missing_declared_source"),
    ] {
        let partial = compare([2, 3, 2], source, Some(producer), declared, bazel_bound).unwrap();
        assert_eq!(partial["matched"], true);
        assert_eq!(partial["sha256"], result["sha256"]);
        assert_eq!(partial["path_roles"], json!({"matched": false, "reason": reason}));
    }
    assert_eq!(compare([2, 2, 3], &source, Some(4), Ok(true), true), Err(PAIR));
}


#[test]
fn direct_alias_role_commitment_preserves_order_branch_name_and_coordinates() {
    let coordinate = |action, output| InputRef::Produced { action, output }.pack().unwrap();
    let a = coordinate(1, 2);
    let m = coordinate(1, 3);
    let b = coordinate(2, 0);
    let digest = |branch, rows: &[(&str, u8, PackedInputRef, PackedInputRef)]| {
        let mut writer = DirectAliasRoles::new(branch).unwrap();
        for &(name, role, object, input) in rows {
            writer.record(name, role, object, input).unwrap();
        }
        writer.finish()
    };
    let correct = [("a", 1, a, m), ("b", 0, b, b)];
    let expected = digest("metadata", &correct);
    assert_eq!(expected["members"], 2);
    assert_ne!(expected, digest("objects", &correct));
    assert_ne!(expected, digest("metadata", &[correct[1], correct[0]]));
    assert_ne!(expected, digest("metadata", &[("foreign", 1, a, m), correct[1]]));
    assert_ne!(expected, digest("metadata", &[("a", 0, a, a), correct[1]]));
    assert_ne!(expected, digest("metadata", &[("a", 1, a, b), correct[1]]));
}
