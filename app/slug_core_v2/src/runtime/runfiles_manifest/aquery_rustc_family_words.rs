//! Ordered argument evidence for Rustc actions on the paired graph.
//! Raw words match by position. Only roles authenticated on both sides may
//! replace a word, and the original literal and role checks remain mandatory.

use std::collections::BTreeMap;
use std::collections::BTreeSet;

use serde_json::Value;
use serde_json::json;
use sha2::Digest;
use sha2::Sha256;

use super::super::edges::EdgeGraph;
use super::super::edges::InputRef;
use super::super::edges::PackedInputRef;
use super::super::rustc_crate_root;
use super::super::rustc_wrapper_pair::WordIdentity;
use super::super::rustc_wrapper_pair::WordRole;
use super::super::rustc_wrapper_pair::{self as pair};
use super::RUSTC_ROLE_NAMES;
use super::RustcRawRow;
use super::RustcRole;
use super::debit_role_quote;
use super::rustc_sha;
use crate::runtime::aquery_receipt::RUSTC_FILE_ROLE_VISITS;
use crate::runtime::aquery_receipt::rustc_wrapper::ArtifactSlot;
use crate::runtime::aquery_receipt::rustc_wrapper::CliPaths;
use crate::runtime::aquery_receipt::rustc_wrapper::FamilyLinks;
use crate::runtime::aquery_receipt::rustc_wrapper::FamilyPaths;
use crate::runtime::aquery_receipt::rustc_wrapper::FamilyRequest;
use crate::runtime::aquery_receipt::rustc_wrapper::LogicalWords;
use crate::runtime::aquery_receipt::rustc_wrapper::MAX_FILES;
use crate::runtime::aquery_receipt::rustc_wrapper::MAX_LINK_ROLES;
use crate::runtime::aquery_receipt::rustc_wrapper::MAX_LONG_ARGS;
use crate::runtime::aquery_receipt::rustc_wrapper::MAX_LONG_DIRECT;
use crate::runtime::aquery_receipt::rustc_wrapper::MAX_LONG_SEARCH;
use crate::runtime::aquery_receipt::rustc_wrapper::MAX_TREE_ROLES;
use crate::runtime::aquery_receipt::rustc_wrapper::MAX_WIDE_SEARCH;
use crate::runtime::aquery_receipt::rustc_wrapper::MAX_WIDE_TREES;
use crate::runtime::aquery_receipt::rustc_wrapper::TreeRole;
use crate::runtime::aquery_receipt::rustc_wrapper::WrapperOperand;
use crate::runtime::aquery_receipt::rustc_wrapper::rendered_word_grammar;

const INVALID: &str = "rustc_family_ordered_capture";
const LIMIT: &str = "rustc_family_ordered_work";
const ROLE: &str = "rustc_family_ordered_role";
const GENERATED_LOOKUPS: usize = 256;

type Hash = [u8; 32];
type Wire = (u32, String, (usize, u32), Option<Value>);

// rustc.bzl:288–292 carries proc-macro build infos without their link
// search Files. Count the transitive trees separately from the arguments,
// excluding OUT_DIR itself and its final, repeated substitution. This
// recognizes an authenticated prefix. The reader below also checks the
// tighter tree limit for ordinary searches before admitting any prefix.
fn cargo_trees(len: usize, envs: usize, args: usize) -> Option<usize> {
    if !(1..=2).contains(&envs) || !(3..=MAX_FILES).contains(&args) {
        return None;
    }
    let trees = len.checked_sub(envs + args + 2)?;
    let max = if envs == 1 { MAX_WIDE_TREES } else { args };
    ((args - 2..=max).contains(&trees) && trees < MAX_TREE_ROLES).then_some(trees)
}

fn cargo_positions(
    envs: usize,
    args: usize,
    trees: usize,
) -> impl Iterator<Item = (usize, WrapperOperand)> {
    let out = envs + args;
    (0..out + trees + 2).map(move |i| {
        let kind = if i < envs {
            WrapperOperand::Env
        } else if i < out {
            WrapperOperand::Arg
        } else if i == out {
            WrapperOperand::Tree(TreeRole::OutDir)
        } else {
            WrapperOperand::Tree(TreeRole::SubstDir)
        };
        let literals = if i < out { 0 } else { 6 };
        (2 * (i + 1) + literals, kind)
    })
}

fn cargo_operands(
    value: Value,
    launch: usize,
    hashes: &[Hash],
    search: usize,
) -> Result<Vec<(usize, WrapperOperand, u32)>, &'static str> {
    let entries = value.as_array().ok_or(INVALID)?;
    let wide = search > MAX_LINK_ROLES;
    let max = if wide {
        MAX_FILES + MAX_WIDE_TREES + 3
    } else {
        2 * MAX_FILES + 4
    };
    if entries.len() > max || launch != 8 + 2 * entries.len() || launch > hashes.len() {
        return Err(INVALID);
    }
    let envs = 1 + usize::from(hashes.get(3) == Some(&hash("--env-file")));
    let arg = hash("--arg-file");
    let args = (1 + 2 * envs..launch)
        .step_by(2)
        .take_while(|&at| hashes[at] == arg)
        .count();
    let trees = cargo_trees(entries.len(), envs, args).ok_or(INVALID)?;
    let out = envs + args;
    if wide && envs != 1
        || !wide && trees > args
        || search == 0 && (args != 3 || trees != 1)
        || !literal_substitutions(hashes, 1 + 2 * out)
    {
        return Err(INVALID);
    }
    let rows: Vec<(usize, u32)> = serde_json::from_value(value).map_err(|_| INVALID)?;
    let mut result = Vec::new();
    result.try_reserve_exact(rows.len()).map_err(|_| LIMIT)?;
    let local = rows[out].1;
    let mut seen = BTreeSet::new();
    let mut local_substs = 0;
    for (i, (&(at, id), (position, kind))) in rows
        .iter()
        .zip(cargo_positions(envs, args, trees))
        .enumerate()
    {
        if at != position || id == 0 || hashes.get(at - 1) != Some(&hash(kind.flag())) {
            return Err(INVALID);
        }
        if i > out && id == local {
            local_substs += 1;
        } else if !seen.insert(id) {
            return Err(INVALID);
        }
        result.push((at, kind, id));
    }
    if local_substs != 2 || rows.last().ok_or(INVALID)?.1 != local {
        return Err(INVALID);
    }
    if search == 0 && envs == 1 && !clean_wrapper_slots(hashes, launch, None) {
        return Err(INVALID);
    }
    Ok(result)
}

// The literal pair in rustc.bzl:1355–1360 follows both mapped batches.
// Neither word acquires a File role. Their hashes must also match Slug.
fn clean_wrapper_slots(hashes: &[Hash], launch: usize, link: Option<&Links<u32>>) -> bool {
    let forbidden = ["--env-file", "--arg-file", "--out-dir", "--subst"].map(hash);
    let marker = hash("--extern");
    let name = hash("proc_macro");
    let mut found = None;
    for (at, word) in hashes.iter().enumerate() {
        if (at >= launch || at % 2 == 0) && forbidden.contains(word) {
            return false;
        }
        if *word == marker && found.replace(at).is_some() {
            return false;
        }
        if *word == name && found.map(|start| start + 1) != Some(at) {
            return false;
        }
    }
    let Some(link) = link else {
        return found.is_none();
    };
    let kind = hash("--crate-type=proc-macro");
    if found.is_none() && hashes.get(launch + 3) != Some(&kind) {
        return true;
    }
    let editions = ["--edition=2018", "--edition=2021", "--edition=2024"].map(hash);
    let Some(at) = found else {
        return !hashes.iter().any(|word| editions.contains(word));
    };
    let start = link.direct[0].0;
    let mut edition = None;
    if link.search.last().map(|s| s.0 + 1) != Some(at)
        || hashes.get(at + 1) != Some(&name)
        || hashes.get(launch + 3) != Some(&kind)
        || launch + 3 >= start
    {
        return false;
    }
    let invalid = [
        "--edition=2015",
        "--edition",
        "--crate-type",
        "--crate-type=rlib",
        "--crate-type=lib",
        "--crate-type=bin",
        "--crate-type=dylib",
        "--crate-type=cdylib",
        "--crate-type=staticlib",
    ]
    .map(hash);
    for (i, word) in hashes.iter().enumerate() {
        if invalid.contains(word)
            || *word == kind && i != launch + 3
            || editions.contains(word)
                && (i <= launch + 3 || i >= start || edition.replace(i).is_some())
        {
            return false;
        }
    }
    edition.is_some()
}

// v3 null and singleton env retain their original meaning. The extended
// form is one complete pinned wrapper prefix. Roles never come from wire.
fn wrapper_operands(
    wire: Option<Value>,
    launch: usize,
    hashes: &[Hash],
) -> Result<Vec<(usize, WrapperOperand, u32)>, &'static str> {
    let Some(value) = wire else {
        return Ok(Vec::new());
    };
    if value.as_array().is_some_and(|row| row.len() == 2) {
        let (at, id): (usize, u32) = serde_json::from_value(value).map_err(|_| INVALID)?;
        if id == 0
            || at < 2
            || at % 2 != 0
            || at >= launch - 1
            || hashes[at - 1] != hash("--env-file")
            || (1..launch - 1)
                .step_by(2)
                .any(|i| i != at - 1 && hashes[i] == hashes[at - 1])
        {
            return Err(INVALID);
        }
        return Ok(vec![(at, WrapperOperand::Env, id)]);
    }
    cargo_operands(value, launch, hashes, 0)
}

fn literal_substitutions(hashes: &[Hash], start: usize) -> bool {
    [
        "--subst",
        "pwd=${pwd}",
        "--subst",
        "exec_root=${exec_root}",
        "--subst",
        "output_base=${output_base}",
    ]
    .into_iter()
    .enumerate()
    .all(|(i, word)| hashes.get(start + i) == Some(&hash(word)))
}

// rustc.bzl adds one File-derived substitution per transitive build script.
// Accept this prefix only in full. The wrapper without a generated env File
// starts the three literal substitutions immediately after the executable.
fn extern_operands(
    mut fields: serde_json::Map<String, Value>,
    link: &Links<u32>,
    launch: usize,
    hashes: &[Hash],
) -> Result<Vec<(usize, WrapperOperand, u32)>, &'static str> {
    let multi = link.search.len() > 1;
    let long = link.search.len() > MAX_WIDE_SEARCH;
    // Only the envless transitive prefix has a larger argument batch.
    // Keep the local Cargo and ordinary wrapper limits independent.
    if long && (fields.contains_key("cargo") || fields.get("env") != Some(&Value::Null)) {
        return Err(INVALID);
    }
    if let Some(cargo) = fields.remove("cargo") {
        if !fields.is_empty() {
            return Err(INVALID);
        }
        let operands = cargo_operands(cargo, launch, hashes, link.search.len())?;
        let toml = operands[1].1 == WrapperOperand::Env;
        if !clean_wrapper_slots(hashes, launch, toml.then_some(link)) {
            return Err(INVALID);
        }
        return Ok(operands);
    }
    let env = fields.remove("env").ok_or(INVALID)?;
    let trees = fields.remove("trees");
    let mut operands = wrapper_operands((!env.is_null()).then_some(env), launch, hashes)?;
    let has_env = match operands.as_slice() {
        [(_, WrapperOperand::Env, _)] => true,
        [] if trees.is_some() => false,
        _ => return Err(INVALID),
    };
    // One registered AddAll follows the optional environment File. Keep
    // the singleton representation unambiguous and require all flags in
    // the original command, even if a sidecar leaves a pair out.
    let array_size = if long {
        MAX_FILES + 1..=MAX_LONG_ARGS
    } else {
        2..=MAX_FILES
    };
    let args = match (fields.remove("arg"), fields.remove("args")) {
        (None, None) => Vec::new(),
        (Some(arg), None) => vec![arg],
        (None, Some(Value::Array(rows))) if array_size.contains(&rows.len()) => rows,
        _ => return Err(INVALID),
    };
    let start = operands.len();
    let arg_count = args.len();
    if link.search.len() > MAX_LINK_ROLES && arg_count < 3 {
        return Err(INVALID);
    }
    operands.try_reserve_exact(arg_count).map_err(|_| LIMIT)?;
    for value in args {
        let (at, id): (usize, u32) = serde_json::from_value(value).map_err(|_| INVALID)?;
        if at != 2 * (operands.len() + 1) || id == 0 || operands.iter().any(|op| op.2 == id) {
            return Err(INVALID);
        }
        operands.push((at, WrapperOperand::Arg, id));
    }
    let flag = hash("--arg-file");
    let env_flag = hash("--env-file");
    if !fields.is_empty()
        || (multi || arg_count != 0) && trees.is_none()
        || hashes.iter().enumerate().any(|(i, h)| {
            let argument = i % 2 == 1 && (start..operands.len()).contains(&(i / 2));
            (*h == flag) != argument || arg_count >= 2 && (*h == env_flag) != (has_env && i == 1)
        })
    {
        return Err(INVALID);
    }
    let Some(trees) = trees else {
        return Ok(operands);
    };
    let count = trees.as_array().ok_or(INVALID)?.len();
    let first = 8 + 2 * operands.len();
    // The release binary alone has a generated crate root and one
    // cargo_manifest_dir substitution before the transitive trees.
    if !literal_substitutions(hashes, first - 7) {
        return Err(INVALID);
    }
    let first = if link.search.len() == CLI_SEARCH {
        if first != CLI_MANIFEST || count != 51 || hashes.get(first - 1) != Some(&hash("--subst")) {
            return Err(INVALID);
        }
        first + 2
    } else {
        first
    };
    if count > MAX_TREE_ROLES
        || count < arg_count
        || count == 0 && !multi && has_env
        || !has_env && arg_count == 1 && count != 1
        || has_env && operands[0].0 != 2
        || launch != first + 2 * count
    {
        return Err(INVALID);
    }
    if !has_env
        && (arg_count == 1 || !multi && count == 0)
        && !clean_wrapper_slots(hashes, launch, (arg_count == 1).then_some(link))
    {
        return Err(INVALID);
    }
    operands.try_reserve_exact(count).map_err(|_| LIMIT)?;
    let subst = hash("--subst");
    let rows: Vec<(usize, u32)> = serde_json::from_value(trees).map_err(|_| INVALID)?;
    for (i, (at, id)) in rows.into_iter().enumerate() {
        if at != first + 2 * i
            || id == 0
            || hashes.get(at - 1) != Some(&subst)
            || operands.iter().any(|e| e.2 == id)
        {
            return Err(INVALID);
        }
        operands.push((at, WrapperOperand::Tree(TreeRole::SubstDir), id));
    }
    Ok(operands)
}

// The two AddAll calls have independent order. The old singleton is
// exactly the case where both lists contain the same one File.
pub(in super::super) struct Links<T> {
    direct: Vec<(usize, T, String)>,
    pub(in super::super) search: Vec<(usize, T)>,
}

impl Links<u32> {
    fn read(
        fields: &mut serde_json::Map<String, Value>,
        row: &RustcRawRow,
        source: usize,
        sysroot: usize,
        hashes: &[Hash],
    ) -> Result<Self, &'static str> {
        let [direct, search, _] = row.6.4;
        let max_direct = if search > MAX_WIDE_SEARCH {
            MAX_LONG_DIRECT
        } else if search > MAX_LINK_ROLES {
            MAX_FILES
        } else {
            search
        };
        let cli = fields.contains_key("cli");
        if cli && (direct != 1 || search != CLI_SEARCH)
            || !cli
                && (!(1..=MAX_LONG_SEARCH).contains(&search) || !(1..=max_direct).contains(&direct))
        {
            return Err(INVALID);
        }
        let block = if search == 1 {
            let (at, id, name): (usize, u32, String) =
                serde_json::from_value(fields.remove("extern").ok_or(INVALID)?)
                    .map_err(|_| INVALID)?;
            Self {
                direct: vec![(at, id, name)],
                search: vec![(at.checked_add(1).ok_or(INVALID)?, id)],
            }
        } else {
            let mut take = |key: &str, count| {
                fields
                    .remove(key)
                    .filter(|v| v.as_array().is_some_and(|array| array.len() == count))
                    .ok_or(INVALID)
            };
            Self {
                direct: serde_json::from_value(take("externs", direct)?).map_err(|_| INVALID)?,
                search: serde_json::from_value(take("search", search)?).map_err(|_| INVALID)?,
            }
        };
        let start = block.direct[0].0;
        let end = start.checked_add(direct + search).ok_or(INVALID)?;
        let range = start..end;
        if start <= source
            || end > hashes.len()
            || range.contains(&sysroot)
            || row.7.iter().any(|(at, _, _, _)| range.contains(at))
        {
            return Err(INVALID);
        }
        let mut files = BTreeSet::new();
        for (i, &(at, id)) in block.search.iter().enumerate() {
            if at != start + direct + i
                || id == 0
                || id == row.0
                || !files.insert(id)
                || row.7.iter().any(|(_, _, raw, _)| *raw == id)
            {
                return Err(INVALID);
            }
        }
        let mut aliases = BTreeSet::new();
        for (i, (at, id, name)) in block.direct.iter().enumerate() {
            if *at != start + i
                || !files.remove(id)
                || name.is_empty()
                || name.len() > 256
                || !name.bytes().enumerate().all(|(i, b)| {
                    b == b'_' || b.is_ascii_alphabetic() || i > 0 && b.is_ascii_digit()
                })
                || !aliases.insert(name)
            {
                return Err(INVALID);
            }
        }
        Ok(block)
    }

    fn bind(
        self,
        files: &[(PackedInputRef, String)],
        hashes: &[Hash],
    ) -> Result<Links<PackedInputRef>, &'static str> {
        if files.len() != self.search.len() {
            return Err(INVALID);
        }
        let mut directories = BTreeSet::new();
        let mut by_id = BTreeMap::new();
        let mut search = Vec::with_capacity(files.len());
        for ((at, id), (input, path)) in self.search.into_iter().zip(files) {
            let (dir, _) = path.rsplit_once('/').ok_or(INVALID)?;
            if dir.is_empty()
                || !directories.insert(dir)
                || path.contains(['=', '\\', '\r', '\n'])
                || !(path.ends_with(".rlib") || path.ends_with(".so"))
                || hashes[at] != hash(&format!("-Ldependency={dir}"))
            {
                return Err(INVALID);
            }
            by_id.insert(id, (*input, path));
            search.push((at, *input));
        }
        let mut direct = Vec::with_capacity(self.direct.len());
        for (at, id, name) in self.direct {
            let &(input, path) = by_id.get(&id).ok_or(INVALID)?;
            if hashes[at] != hash(&format!("--extern={name}={path}")) {
                return Err(INVALID);
            }
            direct.push((at, input, name));
        }
        Ok(Links { direct, search })
    }
}

const CLI_SEARCH: usize = 284;
const CLI_MANIFEST: usize = 86;
const CLI_ROOT: usize = 191;

#[derive(Clone, Copy)]
pub(in super::super) struct Cli<T> {
    pub(in super::super) primary: T,
    pub(in super::super) root: T,
    pub(in super::super) files: [T; 2],
}

impl Cli<u32> {
    fn read(
        value: Value,
        row: &RustcRawRow,
        (position, marker): (usize, u32),
        hashes: &[Hash],
        link: &Links<u32>,
        operands: &[(usize, WrapperOperand, u32)],
    ) -> Result<Self, &'static str> {
        let Value::Object(mut fields) = value else {
            return Err(INVALID);
        };
        let (at, root): (usize, u32) =
            serde_json::from_value(fields.remove("root").ok_or(INVALID)?).map_err(|_| INVALID)?;
        let files: [u32; 2] =
            serde_json::from_value(fields.remove("files").ok_or(INVALID)?).map_err(|_| INVALID)?;
        let pinned = [
            (0, "wrapper"),
            (190, "compiler"),
            (195, "primary_out_dir"),
            (202, "emit_link"),
        ];
        // rustc.bzl:1169-1171 emits the generated root, name and type.
        // The held CLI has one direct extern followed by exactly 284
        // search words and the final sysroot. No proc-macro literal pair.
        if fields.len() != 1
            || fields.get("manifest").and_then(Value::as_u64) != Some(CLI_MANIFEST as u64)
            || at != CLI_ROOT
            || row.6.0 != 510
            || !row
                .7
                .iter()
                .map(|role| (role.0, role.1.as_str()))
                .eq(pinned)
            || hashes[192] != hash("--crate-name=slug")
            || hashes[193] != hash("--crate-type=bin")
            || !clean_wrapper_slots(hashes, 190, None)
            || !matches!(link.direct.as_slice(), [(224, _, alias)] if alias == "slug_cli_v2")
            || position != 509
            || files[0] == files[1]
            || files.contains(&root)
            || [root, files[0], files[1]].iter().any(|&id| {
                id == 0
                    || id == row.0
                    || id == marker
                    || row.7.iter().any(|r| r.2 == id)
                    || operands.iter().any(|e| e.2 == id)
                    || link.search.iter().any(|s| s.1 == id)
            })
        {
            return Err(INVALID);
        }
        Ok(Self {
            primary: row.0,
            root,
            files,
        })
    }
}

pub(in super::super) struct Request {
    pub(in super::super) primary: u32,
    pub(in super::super) compiler: u32,
    pub(in super::super) marker: u32,
    pub(in super::super) bootstrap: Option<u32>,
    pub(in super::super) cli: Option<Cli<u32>>,
    pub(in super::super) operands: Vec<(usize, WrapperOperand, u32)>,
    pub(in super::super) link: Option<Links<u32>>,
    source: usize,
    position: usize,
    words: LogicalWords,
}

pub(in super::super) struct Bound {
    primary: u32,
    words: LogicalWords,
    position: usize,
    donor: PackedInputRef,
    bootstrap: Option<PackedInputRef>,
    cli: Option<Cli<PackedInputRef>>,
    operands: Vec<(usize, WrapperOperand, PackedInputRef)>,
    link: Option<Links<PackedInputRef>>,
    stdlib: pair::BoundStdlibSearch,
    reserved: Option<FamilyRequest>,
    lookups_paid: bool,
}

fn hash(word: &str) -> Hash {
    Sha256::digest(word.as_bytes()).into()
}

pub(super) fn read(
    value: Value,
    raw: &BTreeMap<u32, RustcRawRow>,
) -> Result<BTreeMap<u32, Request>, &'static str> {
    if !value.as_array().is_some_and(|v| v.len() <= raw.len()) {
        return Err(INVALID);
    }
    let rows: Vec<Wire> = serde_json::from_value(value).map_err(|_| INVALID)?;
    let mut requests = BTreeMap::new();
    let mut previous = 0;
    for (primary, packed, (position, marker), wrapper) in rows {
        let row = raw.get(&primary).ok_or(INVALID)?;
        let (count, digest, _, _, opened) = &row.6;
        if primary <= previous
            || row.1 != "Rustc"
            || marker == 0
            || packed.len() != count * 64
            || !packed.is_ascii()
        {
            return Err(INVALID);
        }
        previous = primary;
        let mut hashes = Vec::new();
        hashes.try_reserve_exact(*count).map_err(|_| LIMIT)?;
        for chunk in packed.as_bytes().chunks_exact(64) {
            hashes.push(rustc_sha(std::str::from_utf8(chunk).map_err(|_| INVALID)?)?);
        }
        let (launch, _, compiler, _) = row.7.iter().find(|r| r.1 == "compiler").ok_or(INVALID)?;
        let source = launch + 1;
        let script = wrapper
            .as_ref()
            .is_some_and(|v| v.get("bootstrap").is_some());
        if *launch < 2
            || launch % 2 != 0
            || source >= position
            || position >= *count
            || hashes[launch - 1] != hash("--")
            || row
                .7
                .first()
                .is_none_or(|r| r.1 != if script { "compiler" } else { "wrapper" })
        {
            return Err(INVALID);
        }
        let mut bootstrap = None;
        let mut cli = None;
        let (operands, link) = match wrapper {
            Some(Value::Object(mut fields)) if script => {
                let (at, id): (usize, u32) =
                    serde_json::from_value(fields.remove("bootstrap").ok_or(INVALID)?)
                        .map_err(|_| INVALID)?;
                if at != 0
                    || id == 0
                    || id == primary
                    || id == marker
                    || row.7.iter().any(|r| r.2 == id || r.1 == "wrapper")
                    || *launch != 2
                    || hashes[2..].contains(&hash("--"))
                    || !clean_wrapper_slots(&hashes, *launch, None)
                {
                    return Err(INVALID);
                }
                let link = match opened[..2] {
                    [0, 0] => None,
                    [1, 1] => {
                        let link = Links::read(&mut fields, row, source, position, &hashes)?;
                        if link.search[0].1 == id || link.search[0].1 == marker {
                            return Err(INVALID);
                        }
                        Some(link)
                    }
                    _ => return Err(INVALID),
                };
                if !fields.is_empty() {
                    return Err(INVALID);
                }
                bootstrap = Some(id);
                (Vec::new(), link)
            }
            Some(Value::Object(mut fields)) => {
                let link = Links::read(&mut fields, row, source, position, &hashes)?;
                let extra = fields.remove("cli");
                let operands = extern_operands(fields, &link, *launch, &hashes)?;
                if let Some(extra) = extra {
                    cli = Some(Cli::read(
                        extra,
                        row,
                        (position, marker),
                        &hashes,
                        &link,
                        &operands,
                    )?);
                }
                let overlap = if link.search.len() > MAX_LINK_ROLES {
                    let ids = operands.iter().map(|e| e.2).collect::<BTreeSet<_>>();
                    link.search.iter().any(|s| ids.contains(&s.1))
                } else {
                    operands
                        .iter()
                        .any(|e| link.search.iter().any(|s| e.2 == s.1))
                };
                if overlap {
                    return Err(INVALID);
                }
                (operands, Some(link))
            }
            other if opened[..2] == [0, 0] => (wrapper_operands(other, *launch, &hashes)?, None),
            _ => return Err(INVALID),
        };
        for (at, _, _, digest) in &row.7 {
            if *at == source
                || *at == position
                || operands.iter().any(|e| e.0 == *at)
                || hashes[*at] != rustc_sha(digest)?
            {
                return Err(INVALID);
            }
        }
        let words = LogicalWords {
            raw_sha256: rustc_sha(digest)?,
            hashes,
            primary_roles: Vec::new(),
            grammar: None,
        };
        requests.insert(
            primary,
            Request {
                primary,
                compiler: *compiler,
                marker,
                bootstrap,
                cli,
                position,
                source,
                words,
                operands,
                link,
            },
        );
    }
    Ok(requests)
}

// Both cache helpers already decrease their own local allowance on every
// visited member. Settle the exact spend on success and on early refusal.
fn window<T>(
    work: &mut usize,
    f: impl FnOnce(&mut usize) -> Result<T, &'static str>,
) -> Result<T, &'static str> {
    let offered = (*work).min(RUSTC_FILE_ROLE_VISITS);
    let mut left = offered;
    let result = f(&mut left);
    *work -= offered - left;
    result
}

impl Request {
    pub(in super::super) fn bind(
        self,
        donor: PackedInputRef,
        root: &str,
        bootstrap: Option<(PackedInputRef, Hash)>,
        cli: Option<(Cli<PackedInputRef>, [Hash; 2])>,
        inputs: Vec<(usize, PackedInputRef, Hash)>,
        extern_files: &[(PackedInputRef, String)],
        work: &mut usize,
        visit: impl FnOnce(
            &mut usize,
            &mut dyn FnMut(PackedInputRef, Hash, &mut usize) -> Result<(), &'static str>,
        ) -> Result<(), &'static str>,
    ) -> Result<Bound, &'static str> {
        if self.words.hashes[self.position] != hash(&format!("--sysroot={root}"))
            || self.operands.len() != inputs.len()
        {
            return Err(INVALID);
        }
        let cli = match (self.cli, cli) {
            (Some(_), Some((bound, [root, manifest])))
                if self.words.hashes[CLI_ROOT] == root
                    && self.words.hashes[CLI_MANIFEST] == manifest =>
            {
                Some(bound)
            }
            (None, None) => None,
            _ => return Err(INVALID),
        };
        let bootstrap = match (self.bootstrap, bootstrap) {
            (Some(_), Some((input, digest))) if self.words.hashes[0] == digest => Some(input),
            (None, None) => None,
            _ => return Err(INVALID),
        };
        let mut operands = Vec::new();
        operands
            .try_reserve_exact(inputs.len())
            .map_err(|_| LIMIT)?;
        for ((at, role, _), (position, input, digest)) in self.operands.into_iter().zip(inputs) {
            if at != position || self.words.hashes[at] != digest {
                return Err(INVALID);
            }
            operands.push((at, role, input));
        }
        if self.link.is_none() && operands.len() == 7 {
            bind_local_cargo(&operands, 4, work)?;
        }
        if let Some(link) = &self.link {
            // Each search File belongs to a distinct Cargo action. Local
            // flags share the last search producer and have separate slots.
            let args = if let Some(out) = cargo_directory(&operands) {
                bind_local_cargo(&operands, out, work)?;
                &operands[cargo_envs(&operands)..out - 2]
            } else {
                link_args(&operands)
            };
            if link.search.len() > MAX_LINK_ROLES {
                bind_wide_scripts(&operands, args, work)?;
            } else {
                for (i, &(_, _, file)) in args.iter().enumerate() {
                    if !debit_role_quote(work, operands.len() + i) {
                        return Err(LIMIT);
                    }
                    let InputRef::Produced { action, .. } = file.unpack() else {
                        return Err(INVALID);
                    };
                    let same_script = |other: PackedInputRef| matches!(other.unpack(), InputRef::Produced { action: producer, .. } if producer == action);
                    if args[..i].iter().any(|&(_, _, other)| same_script(other))
                        || !operands.iter().any(|&(_, kind, tree)| {
                            matches!(kind, WrapperOperand::Tree(TreeRole::SubstDir))
                                && tree != file
                                && same_script(tree)
                        })
                    {
                        return Err(INVALID);
                    }
                }
            }
        }
        let link = match self.link {
            Some(link) => Some(link.bind(extern_files, &self.words.hashes)?),
            None if extern_files.is_empty() => None,
            None => return Err(INVALID),
        };
        let stdlib = window(work, |budget| {
            pair::bind_stdlib_search_words_metered(budget, &self.words, self.source, visit)
        })?;
        Ok(Bound {
            primary: self.primary,
            words: self.words,
            position: self.position,
            donor,
            bootstrap,
            cli,
            operands,
            link,
            stdlib,
            reserved: None,
            lookups_paid: false,
        })
    }
}

// Every argument must consume its own script producer. The local Cargo
// tree can appear twice in the prefix, always at the same output slot.
fn bind_wide_scripts(
    operands: &[(usize, WrapperOperand, PackedInputRef)],
    args: &[(usize, WrapperOperand, PackedInputRef)],
    work: &mut usize,
) -> Result<(), &'static str> {
    if !debit_role_quote(work, 2 * (operands.len() + args.len())) {
        return Err(LIMIT);
    }
    let mut trees = BTreeMap::new();
    for &(_, kind, tree) in operands {
        if kind != WrapperOperand::Tree(TreeRole::SubstDir) {
            continue;
        }
        let InputRef::Produced { action, .. } = tree.unpack() else {
            return Err(INVALID);
        };
        if trees
            .insert(action, tree)
            .is_some_and(|prior| prior != tree)
        {
            return Err(INVALID);
        }
    }
    for &(_, _, file) in args {
        let InputRef::Produced { action, .. } = file.unpack() else {
            return Err(INVALID);
        };
        if trees.remove(&action).ok_or(INVALID)? == file {
            return Err(INVALID);
        }
    }
    Ok(())
}

fn bind_local_cargo(
    operands: &[(usize, WrapperOperand, PackedInputRef)],
    out: usize,
    work: &mut usize,
) -> Result<(), &'static str> {
    if !debit_role_quote(work, 2 * operands.len()) {
        return Err(LIMIT);
    }
    let local = operands.get(out).filter(|_| out >= 4).ok_or(INVALID)?.2;
    let InputRef::Produced { action, .. } = local.unpack() else {
        return Err(INVALID);
    };
    let mut outputs = BTreeSet::new();
    let mut local_substs = 0;
    let script = cargo_envs(operands).checked_sub(1).ok_or(INVALID)?;
    let mut other_trees = BTreeSet::new();
    for (i, &(_, _, file)) in operands.iter().enumerate() {
        let InputRef::Produced {
            action: producer,
            output,
        } = file.unpack()
        else {
            return Err(INVALID);
        };
        if i > out {
            if producer == action {
                if file != local {
                    return Err(INVALID);
                }
                local_substs += 1;
            } else if !other_trees.insert(producer) {
                return Err(INVALID);
            }
        } else if i == script || i >= out - 3 {
            if producer != action || !outputs.insert(output) {
                return Err(INVALID);
            }
        } else if producer == action {
            return Err(INVALID);
        }
    }
    if local_substs != 2 || operands.last().ok_or(INVALID)?.2 != local {
        return Err(INVALID);
    }
    Ok(())
}

fn link_args<T>(operands: &[(usize, WrapperOperand, T)]) -> &[(usize, WrapperOperand, T)] {
    let start = cargo_envs(operands);
    let rest = &operands[start..];
    &rest[..rest
        .iter()
        .take_while(|op| op.1 == WrapperOperand::Arg)
        .count()]
}

// The wire reader has already checked the positions of every prefix
// option. Classify the old parser's limit before resolving the Files so
// a failed binding cannot add new roles to the historical digest.
pub(super) fn extends_wrapper_limit<T>(operands: &[(usize, WrapperOperand, T)]) -> bool {
    operands
        .first()
        .is_some_and(|op| op.1 == WrapperOperand::Arg)
        && operands
            .get(MAX_FILES)
            .is_some_and(|op| op.1 == WrapperOperand::Arg)
}

impl Bound {
    pub(super) fn reserve(&mut self, work: &mut usize) -> Option<FamilyRequest> {
        let request = if self.cli.is_some() {
            FamilyRequest::Cli
        } else if self.bootstrap.is_some() {
            FamilyRequest::Bootstrap {
                link: self.link.is_some(),
            }
        } else if let Some(link) = &self.link {
            let env = self
                .operands
                .first()
                .is_some_and(|o| o.1 == WrapperOperand::Env);
            let args = link_args(&self.operands).len();
            let count = u8::try_from(self.operands.len() - usize::from(env) - args).ok()?;
            let direct = u8::try_from(link.direct.len()).ok()?;
            let search = u16::try_from(link.search.len()).ok()?;
            if let Some(out) = cargo_directory(&self.operands) {
                FamilyRequest::CargoLinks {
                    toml: cargo_envs(&self.operands) == 2,
                    trees: u8::try_from(self.operands.len() - out - 2).ok()?,
                    args: u8::try_from(args).ok()?,
                    direct,
                    search,
                }
            } else if args != 0 {
                FamilyRequest::LinkArg {
                    env,
                    args: u8::try_from(args).ok()?,
                    count,
                    direct,
                    search,
                }
            } else if search > 1 {
                FamilyRequest::MultiExtern {
                    env,
                    count,
                    direct,
                    search,
                }
            } else if count == 0 && env {
                FamilyRequest::SingleExtern
            } else {
                FamilyRequest::ExternTrees { env, count }
            }
        } else {
            match self.operands.len() {
                0 => FamilyRequest::Raw,
                1 => FamilyRequest::Env,
                7 | 8 => FamilyRequest::Cargo {
                    toml: self.operands.len() == 8,
                },
                _ => return None,
            }
        };
        if self.reserved.is_some() || !debit_role_quote(work, request.quote()) {
            return None;
        }
        self.reserved = Some(request);
        Some(request)
    }

    // An absent or failed probe never returns credit. A successful one
    // settles once, even if a subsequent paired comparison refuses.
    fn settle(&mut self, remaining: [usize; 4], work: &mut usize) -> Result<(), &'static str> {
        let unused = self
            .reserved
            .take()
            .ok_or(ROLE)?
            .unused(remaining)
            .ok_or(LIMIT)?;
        *work = work.checked_add(unused).ok_or(LIMIT)?;
        Ok(())
    }

    /// The summary pays for NUL validation and the raw argv digest once.
    /// Pay for per-word hashes, ordered comparison and operand checks,
    /// plus registration and File lookups. Grammar is diagnostic only and
    /// charged separately for at most eight mismatching positions.
    pub(super) fn admit(&mut self, work: &mut usize, scan: usize, retained: usize) -> bool {
        let quote = GENERATED_LOOKUPS + 4 + retained + 3 * scan + self.words.hashes.len();
        if self.reserved.is_none() || self.lookups_paid || !debit_role_quote(work, quote) {
            return false;
        }
        self.lookups_paid = true;
        true
    }

    // A plain command resolves only the donor and at most one generated
    // environment File. With singleton outputs, each translation compares
    // one path per graph. Keep two more path passes for producer and word
    // checks, fixed slot lookups and both worst-case input binary searches.
    fn lookup_spare(&self, bazel: &EdgeGraph, slug: &EdgeGraph, paths: &FamilyPaths<'_>) -> usize {
        if !self.lookups_paid
            || self.bootstrap.is_some()
            || self.link.is_some()
            || paths.link.is_some()
        {
            return 0;
        }
        let cost = |input: PackedInputRef, file: &ArtifactSlot<'_>| {
            let InputRef::Produced { action, .. } = input.unpack() else {
                return GENERATED_LOOKUPS;
            };
            if !bazel
                .actions
                .get(action)
                .is_some_and(|row| row.outputs.len() == 1)
                || !slug
                    .actions
                    .get(file.producer)
                    .is_some_and(|row| row.outputs.len() == 1)
            {
                return GENERATED_LOOKUPS;
            }
            16 + 4 * file.output.path().len().div_ceil(64)
        };
        let env = match (self.operands.as_slice(), paths.operands.as_slice()) {
            ([], []) => 0,
            ([(_, WrapperOperand::Env, input)], [(_, WrapperOperand::Env, file)]) => {
                const SEARCH: usize =
                    super::super::edges::MAX_ACTION_INPUT_MEMBERSHIPS.ilog2() as usize + 2;
                cost(*input, file) + 2 * SEARCH
            }
            _ => return 0,
        };
        GENERATED_LOOKUPS.saturating_sub(cost(self.donor, &paths.donor) + env)
    }
}

pub(in super::super) fn cargo_envs<T>(operands: &[(usize, WrapperOperand, T)]) -> usize {
    operands
        .iter()
        .take_while(|o| o.1 == WrapperOperand::Env)
        .count()
}

// Recognize a local build script by its entire authenticated prefix.
// A transitive wrapper can have the same number of operands.
pub(in super::super) fn cargo_directory<T>(
    operands: &[(usize, WrapperOperand, T)],
) -> Option<usize> {
    let envs = cargo_envs(operands);
    let args = link_args(operands).len();
    let trees = cargo_trees(operands.len(), envs, args)?;
    operands
        .iter()
        .zip(cargo_positions(envs, args, trees))
        .all(|(&(at, kind, _), expected)| (at, kind) == expected)
        .then_some(envs + args)
}

fn cargo_wrapper(operands: &[(usize, WrapperOperand, PackedInputRef)]) -> bool {
    cargo_directory(operands).is_some()
}

fn pair_wrapper(
    (bazel, slug, counterparts): (&EdgeGraph, &EdgeGraph, &[usize]),
    [left, right]: [usize; 2],
    expected: &[(usize, WrapperOperand, PackedInputRef)],
    observed_files: Vec<(u16, WrapperOperand, ArtifactSlot<'_>)>,
    expected_words: &[Hash],
    actual: &[Hash],
    paired: &mut Vec<WordRole<'_>>,
) -> Result<usize, &'static str> {
    if expected.len() != observed_files.len() {
        return Err(ROLE);
    }
    let cargo = cargo_wrapper(expected);
    let mut differences = 0;
    for (&(at, kind, input), (position, observed, file)) in expected.iter().zip(observed_files) {
        if at != usize::from(position) || kind != observed {
            return Err(ROLE);
        }
        let translated = pair::pair_output(bazel, slug, counterparts, input, &file)?;
        if !pair::has_input(bazel, left, input) || !pair::has_input(slug, right, translated) {
            return Err(ROLE);
        }
        if cargo && actual.get(at) != expected_words.get(at) {
            differences += 1;
        }
        paired.push(WordRole {
            position: at,
            identity: pair::logical_artifact(input)?,
            affix: kind.flag(),
        });
    }
    Ok(differences)
}

const BOOTSTRAP_OWNER: &str = "@@rules_rust+//util/process_wrapper:bootstrap_process_wrapper";
const BOOTSTRAP_OUTPUT: &str =
    "external/rules_rust+/util/process_wrapper/bootstrap_process_wrapper.sh";
const BOOTSTRAP_SOURCE: &str =
    "external/rules_rust+/util/process_wrapper/private/process_wrapper.sh";

// A Source ID is local to its graph. The broad projection already checked
// its exact origin, refused path collisions and separated generated inputs.
fn bootstrap_input(
    graph: &EdgeGraph,
    consumer: usize,
    compiler: usize,
    input: PackedInputRef,
) -> Result<(), &'static str> {
    use super::super::inventory::ConfigurationRole;
    let InputRef::Produced { action, output: 0 } = input.unpack() else {
        return Err(ROLE);
    };
    let script = graph.actions.get(action).ok_or(ROLE)?;
    let rustc = graph.actions.get(consumer).ok_or(ROLE)?;
    let tool = graph.actions.get(compiler).ok_or(ROLE)?;
    let [source] = &*script.source_inputs else {
        return Err(ROLE);
    };
    if script.owner != BOOTSTRAP_OWNER
        || script.family != "ExecutableSymlink"
        || script.outputs.len() != 1
        || script.repeated != 0
        || !matches!(script.inputs.as_deref(), Some([]))
        || graph.source_paths.get(*source as usize).map(String::as_str) != Some(BOOTSTRAP_SOURCE)
        || rustc.family != "Rustc"
        || tool.family != "ExecutableSymlink"
        || action == compiler
        || script.config_id == 0
        || [script, rustc, tool]
            .iter()
            .any(|row| row.role != ConfigurationRole::Exec || row.config_id != script.config_id)
        || !pair::has_input(graph, consumer, input)
    {
        return Err(ROLE);
    }
    Ok(())
}

fn pair_bootstrap(
    (bazel, slug, counterparts): (&EdgeGraph, &EdgeGraph, &[usize]),
    [left, right]: [usize; 2],
    roles: &[RustcRole],
    input: PackedInputRef,
    file: &ArtifactSlot<'_>,
    argv: &[String],
    work: &mut usize,
) -> Result<WordRole<'static>, &'static str> {
    // In addition to the normal donor and any externs, pay for the two
    // membership searches, singleton graph reads and path comparisons.
    if !debit_role_quote(
        work,
        2 * (20 + 16) + 4 * file.output.path().len().div_ceil(64),
    ) {
        return Err(LIMIT);
    }
    let compiler = roles.first().ok_or(ROLE)?;
    if compiler.role != 1
        || compiler.position != 2
        || compiler.slot != 0
        || file.output.kind() != slug_build_api_v2::ActionOutputKind::File
        || file.output.root_relative_path() != BOOTSTRAP_OUTPUT
        || argv.first().map(String::as_str) != Some(file.output.path())
    {
        return Err(ROLE);
    }
    bootstrap_input(bazel, left, compiler.producer, input)?;
    let translated = InputRef::Produced {
        action: file.producer,
        output: 0,
    }
    .pack()?;
    bootstrap_input(
        slug,
        right,
        *counterparts.get(compiler.producer).ok_or(ROLE)?,
        translated,
    )?;
    if pair::pair_output(bazel, slug, counterparts, input, file)? != translated {
        return Err(ROLE);
    }
    Ok(WordRole {
        position: 0,
        identity: pair::logical_artifact(input)?,
        affix: "bootstrap_executable",
    })
}

// rustc.bzl:1099-1106 derives the manifest substitution from the primary,
// independently of the generated crate root passed to the compiler.
pub(in super::super) fn cli_hashes(primary: &str, root: &str) -> Result<[Hash; 2], &'static str> {
    let parent = primary.strip_suffix("/slug").ok_or(ROLE)?;
    if !parent.ends_with("/app/slug_cli_v2")
        || root.strip_suffix("/bootstrap_main.rs") != Some(parent)
        || root.contains(['%', '=', '\\', '\r', '\n'])
    {
        return Err(ROLE);
    }
    Ok([hash(root), hash(&format!("cargo_manifest_dir={parent}"))])
}

type CompileData = [(PackedInputRef, PackedInputRef); 2];

fn cli_inputs(
    graph: &EdgeGraph,
    consumer: usize,
    cli: Cli<PackedInputRef>,
    library: usize,
) -> Result<(), &'static str> {
    use super::super::inventory::ConfigurationRole;

    let InputRef::Produced {
        action: producer,
        output,
    } = cli.root.unpack()
    else {
        return Err(ROLE);
    };
    let rustc = graph.actions.get(consumer).ok_or(ROLE)?;
    let link = graph.actions.get(producer).ok_or(ROLE)?;
    let library = graph.actions.get(library).ok_or(ROLE)?;
    if !matches!(cli.primary.unpack(), InputRef::Produced { action, .. } if action == consumer)
        || !rustc_crate_root::has_crate_root_edges(
            graph,
            rustc_crate_root::Coordinates {
                action: consumer,
                producer,
                output,
            },
        )
        || rustc.role != ConfigurationRole::Target
        || rustc.config_id == 0
        || link.role != rustc.role
        || link.config_id != rustc.config_id
        || link.owner != rustc.owner
        || link.repeated != 0
        || library.family != "Rustc"
        || library.role != ConfigurationRole::Target
        || library.owner != "@@//app/slug_cli_v2:slug_cli_v2"
    {
        return Err(ROLE);
    }
    // The release-image transition applies only to the helper. Compare
    // configuration identity within each graph, never across languages.
    let owners = [
        "@@//app/slug_repository_helper_v2:repository_helper_image",
        "@@//app/slug_reapi_v2/worker:native_support_worker",
    ];
    for (i, file) in cli.files.into_iter().enumerate() {
        let InputRef::Produced { action, output: 0 } = file.unpack() else {
            return Err(ROLE);
        };
        let producer = graph.actions.get(action).ok_or(ROLE)?;
        if producer.owner != owners[i]
            || producer.family != "Rustc"
            || producer.outputs.len() != 1
            || producer.role != ConfigurationRole::Target
            || producer.config_id == 0
            || (producer.config_id == rustc.config_id) != (i == 1)
        {
            return Err(ROLE);
        }
    }
    Ok(())
}

fn pair_cli(
    (bazel, slug, counterparts): (&EdgeGraph, &EdgeGraph, &[usize]),
    [left, right]: [usize; 2],
    cli: Cli<PackedInputRef>,
    paths: &CliPaths<'_>,
    links: &Links<PackedInputRef>,
    words: &LogicalWords,
    paired: &mut Vec<WordRole<'_>>,
    work: &mut usize,
) -> Result<CompileData, &'static str> {
    // Two membership searches, fixed declaration checks, and four
    // translations including binary searches over <=32,768 output names.
    if !debit_role_quote(work, 2 * (20 + 32) + 8 * 2) {
        return Err(LIMIT);
    }
    let mut translate = |input, file: &ArtifactSlot<'_>| {
        if !debit_role_quote(work, 24 * file.output.path().len().div_ceil(64)) {
            return Err(LIMIT);
        }
        if file.output.kind() != slug_build_api_v2::ActionOutputKind::File {
            return Err(ROLE);
        }
        pair::pair_output(bazel, slug, counterparts, input, file)
    };
    let other = Cli {
        primary: translate(cli.primary, &paths.primary)?,
        root: translate(cli.root, &paths.root)?,
        files: [
            translate(cli.files[0], &paths.files[0])?,
            translate(cli.files[1], &paths.files[1])?,
        ],
    };
    let InputRef::Produced {
        action: library, ..
    } = links.direct[0].1.unpack()
    else {
        return Err(ROLE);
    };
    cli_inputs(bazel, left, cli, library)?;
    cli_inputs(slug, right, other, *counterparts.get(library).ok_or(ROLE)?)?;
    let [root, manifest] = cli_hashes(paths.primary.output.path(), paths.root.output.path())?;
    if words.hashes.get(CLI_ROOT) != Some(&root)
        || words.hashes.get(CLI_MANIFEST) != Some(&manifest)
    {
        return Err(ROLE);
    }
    paired.push(WordRole {
        position: CLI_ROOT,
        identity: pair::logical_artifact(cli.root)?,
        affix: "crate_root",
    });
    paired.push(WordRole {
        position: CLI_MANIFEST,
        identity: pair::logical_artifact(cli.primary)?,
        affix: "cargo_manifest_dir=dirname",
    });
    Ok([
        (cli.files[0], other.files[0]),
        (cli.files[1], other.files[1]),
    ])
}

// The wrapper, attested search Files and (for the release CLI only)
// compile_data must account for every Rustc input in each graph.
fn dependency_roster(
    graph: &EdgeGraph,
    action: usize,
    mut expected: BTreeSet<PackedInputRef>,
    work: &mut usize,
) -> Result<(), &'static str> {
    let inputs = graph
        .actions
        .get(action)
        .and_then(|row| row.inputs.as_deref())
        .ok_or(ROLE)?;
    if !debit_role_quote(work, inputs.len()) {
        return Err(LIMIT);
    }
    for &input in inputs {
        if let InputRef::Produced { action, .. } = input.unpack() {
            match graph.actions.get(action).ok_or(ROLE)?.family.as_str() {
                "Rustc" if !expected.remove(&input) => return Err(ROLE),
                "RustcMetadata" => return Err(ROLE),
                _ => {}
            }
        }
    }
    expected.is_empty().then_some(()).ok_or(ROLE)
}

impl Links<PackedInputRef> {
    fn pair<'a>(
        &self,
        (bazel, slug, counterparts): (&EdgeGraph, &EdgeGraph, &[usize]),
        [left, right]: [usize; 2],
        wrapper: Option<&RustcRole>,
        require_roster: bool,
        compile_data: Option<CompileData>,
        observed: FamilyLinks<'_>,
        affixes: &'a [String],
        paired: &mut Vec<WordRole<'a>>,
        work: &mut usize,
    ) -> Result<(), &'static str> {
        if self.direct.len() != observed.direct.len()
            || self.direct.len() != affixes.len()
            || self.search.len() != observed.search.len()
            || wrapper.is_some_and(|role| role.role != 0 || role.position != 0)
        {
            return Err(ROLE);
        }
        let check_roster = wrapper.is_none() || require_roster || self.search.len() > 1;
        if check_roster && !debit_role_quote(work, 8 * (self.direct.len() + self.search.len())) {
            return Err(LIMIT);
        }
        // For a wide batch, use the two paid complete roster walks below
        // as the membership checks. Bind each direct slot to its exact
        // search occurrence before consuming the roster. This avoids a
        // second translation and two binary searches per direct File.
        let wide = self.search.len() > MAX_LINK_ROLES;
        let mut pending = BTreeMap::new();
        if wide {
            for ((_, input, _), (_, _, file)) in self.direct.iter().zip(&observed.direct) {
                if pending.insert(*input, file).is_some() {
                    return Err(ROLE);
                }
            }
        }
        let resolve = |input, file: &ArtifactSlot<'_>| {
            let translated = pair::pair_output(bazel, slug, counterparts, input, file)?;
            if file.producer == right
                || !wide
                    && (!pair::has_input(bazel, left, input)
                        || !pair::has_input(slug, right, translated))
            {
                return Err(ROLE);
            }
            Ok(translated)
        };
        let mut expected = BTreeSet::new();
        let mut actual = BTreeSet::new();
        for (&(at, input), (position, file)) in self.search.iter().zip(observed.search) {
            let translated = resolve(input, &file)?;
            if at != position
                || check_roster && (!expected.insert(input) || !actual.insert(translated))
                || wide
                    && pending.remove(&input).is_some_and(|direct| {
                        direct.producer != file.producer
                            || !direct.output.shares_backing_with(file.output)
                    })
            {
                return Err(ROLE);
            }
            paired.push(WordRole {
                position: at,
                identity: pair::logical_artifact(input)?,
                affix: "-Ldependency=dirname",
            });
        }
        if !pending.is_empty() {
            return Err(ROLE);
        }
        if check_roster && let Some(wrapper) = wrapper {
            let other = *counterparts.get(wrapper.producer).ok_or(ROLE)?;
            if !expected.insert(
                InputRef::Produced {
                    action: wrapper.producer,
                    output: wrapper.slot,
                }
                .pack()?,
            ) || !actual.insert(
                InputRef::Produced {
                    action: other,
                    output: wrapper.slot,
                }
                .pack()?,
            ) {
                return Err(ROLE);
            }
        }
        if let Some(files) = compile_data {
            if !check_roster || self.search.len() != CLI_SEARCH {
                return Err(ROLE);
            }
            for (left, right) in files {
                if !expected.insert(left) || !actual.insert(right) {
                    return Err(ROLE);
                }
            }
        }
        if check_roster {
            dependency_roster(bazel, left, expected, work)?;
            dependency_roster(slug, right, actual, work)?;
        }
        for (((at, input, alias), (position, name, file)), affix) in
            self.direct.iter().zip(observed.direct).zip(affixes)
        {
            if *at != position || *alias != name {
                return Err(ROLE);
            }
            if !wide {
                resolve(*input, &file)?;
            }
            paired.push(WordRole {
                position: *at,
                identity: pair::logical_artifact(*input)?,
                affix,
            });
        }
        Ok(())
    }
}

// Replay a subset in render order. Keep the full primary ID, two bounded
// action ordinals and the comparison digest. The host restores the word
// count from the held capture and checks the full v1 digest before use.
const FRAME_BYTES: usize = 4 + 2 + 2 + 32;
const REPLAY_BYTES: usize = 16 << 10;

fn replay_buffer(requested: usize) -> Option<Vec<u8>> {
    let bytes = requested.checked_mul(FRAME_BYTES)?;
    if bytes > REPLAY_BYTES {
        return None;
    }
    let mut frames = Vec::new();
    frames.try_reserve_exact(bytes).ok()?;
    (frames.capacity() == bytes).then_some(frames)
}

fn replay_frame(
    frames: &mut Vec<u8>,
    primary: u32,
    actions: [usize; 2],
    digest: &Hash,
) -> Result<(), &'static str> {
    const MAX: usize = super::super::inventory::MAX_ACTIONS;
    const _: () = assert!(MAX <= u16::MAX as usize + 1);
    if actions.iter().any(|&index| index >= MAX) || frames.capacity() - frames.len() < FRAME_BYTES {
        return Err(LIMIT);
    }
    frames.extend_from_slice(&primary.to_be_bytes());
    for index in actions {
        frames.extend_from_slice(&(index as u16).to_be_bytes());
    }
    frames.extend_from_slice(digest);
    Ok(())
}

pub(super) struct Totals {
    requested: usize,
    frames: Option<Vec<u8>>,
    compared: usize,
    complete: usize,
    env_files: usize,
    single_externs: usize,
    multi_externs: usize,
    link_args: usize,
    link_arg_files: usize,
    direct_files: usize,
    search_files: usize,
    transitive_trees: usize,
    cargo_wrappers: usize,
    cargo_links: usize,
    wrapper_differences: usize,
    prior_wrapper_complete: usize,
    prior_wrapper_digest: Sha256,
    members: usize,
    counts: [usize; 3],
    digest: Sha256,
    plus_primaries: usize,
    prior_complete: usize,
    prior_digest: Sha256,
    open_kinds: BTreeMap<&'static str, usize>,
    refusals: BTreeMap<&'static str, usize>,
    first_open: Option<Value>,
    first_refusal: Option<([usize; 2], &'static str)>,
    pub(super) work: usize,
}

impl Totals {
    pub(super) fn new(requested: usize) -> Self {
        let mut digest = Sha256::new();
        digest.update(b"slug.stage103.ordered-rustc-family\0v1");
        Self {
            requested,
            frames: replay_buffer(requested),
            compared: 0,
            complete: 0,
            env_files: 0,
            single_externs: 0,
            multi_externs: 0,
            link_args: 0,
            link_arg_files: 0,
            direct_files: 0,
            search_files: 0,
            transitive_trees: 0,
            cargo_wrappers: 0,
            cargo_links: 0,
            wrapper_differences: 0,
            prior_wrapper_complete: 0,
            prior_wrapper_digest: digest.clone(),
            members: 0,
            counts: [0; 3],
            prior_digest: digest.clone(),
            digest,
            plus_primaries: 0,
            prior_complete: 0,
            open_kinds: BTreeMap::new(),
            refusals: BTreeMap::new(),
            first_open: None,
            first_refusal: None,
            work: 0,
        }
    }

    pub(super) fn observe(
        &mut self,
        graphs: (&EdgeGraph, &EdgeGraph, &[usize]),
        actions: [usize; 2],
        expected: Result<Bound, &'static str>,
        paths: Option<Result<FamilyPaths<'_>, &'static str>>,
        words: Option<(LogicalWords, &[String])>,
        roles: &[RustcRole],
        roles_equal: bool,
    ) -> bool {
        let result = (|| {
            let mut bound = expected?;
            let paths = paths.ok_or("rustc_family_ordered_unavailable")??;
            bound.settle(paths.unused_visits, &mut self.work)?;
            if !roles_equal || bound.position != paths.position {
                return Err(ROLE);
            }
            let (bazel, slug, counterparts) = graphs;
            let [left, right] = actions;
            let donor = pair::pair_output(bazel, slug, counterparts, bound.donor, &paths.donor)?;
            let (cohort, groups) = window(&mut self.work, |work| {
                pair::compare_stdlib_search_metered(
                    work,
                    bazel,
                    slug,
                    counterparts,
                    left,
                    right,
                    (bound.donor, donor),
                    &bound.stdlib,
                    &paths.stdlib,
                )
            })?;
            let (actual, argv) = words.ok_or(LIMIT)?;
            let (direct, search) = bound
                .link
                .as_ref()
                .map_or((0, 0), |link| (link.direct.len(), link.search.len()));
            let extern_affixes;
            let mut paired = Vec::new();
            paired
                .try_reserve_exact(
                    roles.len()
                        + 1
                        + groups
                        + bound.operands.len()
                        + direct
                        + search
                        + usize::from(bound.bootstrap.is_some())
                        + 2 * usize::from(bound.cli.is_some()),
                )
                .map_err(|_| LIMIT)?;
            let compile_data = match (bound.cli, paths.cli.as_ref()) {
                (Some(cli), Some(observed)) => Some(pair_cli(
                    graphs,
                    actions,
                    cli,
                    observed,
                    bound.link.as_ref().ok_or(ROLE)?,
                    &actual,
                    &mut paired,
                    &mut self.work,
                )?),
                (None, None) => None,
                _ => return Err(ROLE),
            };
            match (bound.bootstrap, paths.bootstrap.as_ref()) {
                (Some(input), Some(file)) => {
                    paired.push(pair_bootstrap(
                        graphs,
                        actions,
                        roles,
                        input,
                        file,
                        argv,
                        &mut self.work,
                    )?);
                    if bound.link.is_none() {
                        dependency_roster(bazel, left, BTreeSet::new(), &mut self.work)?;
                        dependency_roster(slug, right, BTreeSet::new(), &mut self.work)?;
                    }
                }
                (None, None) => {}
                _ => return Err(ROLE),
            }
            for role in roles {
                let output = InputRef::Produced {
                    action: role.producer,
                    output: role.slot,
                }
                .pack()?;
                paired.push(WordRole {
                    position: role.position,
                    identity: pair::logical_artifact(output)?,
                    affix: RUSTC_ROLE_NAMES[role.role],
                });
            }
            paired.push(WordRole {
                position: bound.position,
                identity: pair::logical_artifact(bound.donor)?,
                affix: "--sysroot=dirname",
            });
            let cargo = cargo_wrapper(&bound.operands);
            let spare = bound.lookup_spare(bazel, slug, &paths);
            let differences = pair_wrapper(
                graphs,
                actions,
                &bound.operands,
                paths.operands,
                &bound.words.hashes,
                &actual.hashes,
                &mut paired,
            )?;
            let args = if search == 0 {
                0
            } else {
                link_args(&bound.operands).len()
            };
            match (&bound.link, paths.link) {
                (Some(link), Some(observed)) => {
                    // The alias is literal even when it differs from the
                    // filename. Commit it with the paired File at this position.
                    extern_affixes = link
                        .direct
                        .iter()
                        .map(|(_, _, alias)| format!("--extern={alias}="))
                        .collect::<Vec<_>>();
                    link.pair(
                        graphs,
                        actions,
                        if bound.bootstrap.is_some() {
                            None
                        } else {
                            Some(roles.first().ok_or(ROLE)?)
                        },
                        args != 0 || bound.operands.is_empty(),
                        compile_data,
                        observed,
                        &extern_affixes,
                        &mut paired,
                        &mut self.work,
                    )?;
                }
                (None, None) => {}
                _ => return Err(ROLE),
            }
            for group in 0..groups {
                paired.push(WordRole {
                    position: paths.stdlib.range[0] + 2 * group + 1,
                    identity: WordIdentity::Group {
                        cohort,
                        group: group as u16,
                    },
                    affix: "-L:rust_std.dirname",
                });
            }
            // The positional and paired-File checks above authorize the same
            // substitutions on each side. The common comparator rejects any
            // overlap, missing position, extra argument or unequal raw word.
            paired.sort_unstable_by_key(|role| role.position);
            let mut comparison =
                pair::compare_ordered_words(&bound.words, &actual, &paired, &paired)?;
            for (position, _, grammar) in &mut comparison.sample {
                if let Some(word) = argv.get(*position) {
                    if !debit_role_quote(&mut self.work, 1 + (word.len() + 4).div_ceil(64)) {
                        return Err(LIMIT);
                    }
                    *grammar = rendered_word_grammar(argv, *position);
                }
            }
            if comparison.counts[2] == 0
                && let Some(frames) = &mut self.frames
            {
                replay_frame(frames, bound.primary, actions, &comparison.digest)?;
            }
            self.compared += 1;
            self.plus_primaries += usize::from(paths.primary_has_plus);
            self.members += paths.stdlib.members.len();
            self.cargo_wrappers += usize::from(cargo);
            self.cargo_links += usize::from(cargo && search != 0);
            self.wrapper_differences += differences;
            if search != 0 {
                // The last substitution repeats the local OUT_DIR after
                // the transitive list. Keep it paired, count the list once.
                self.transitive_trees += bound
                    .operands
                    .iter()
                    .filter(|(_, kind, _)| *kind == WrapperOperand::Tree(TreeRole::SubstDir))
                    .count()
                    - usize::from(cargo);
            }
            self.env_files += bound
                .operands
                .iter()
                .filter(|(_, role, _)| *role == WrapperOperand::Env)
                .count();
            for (count, n) in self.counts.iter_mut().zip(comparison.counts) {
                *count += n;
            }
            if comparison.counts[2] != 0 {
                if let Some((_, _, kind)) = comparison.sample.first() {
                    *self.open_kinds.entry(kind).or_default() += 1;
                }
                self.first_open.get_or_insert_with(|| {
                    json!({
                        "actions":actions, "words":[bound.words.hashes.len(), actual.hashes.len()],
                        "first":comparison.first, "sample":comparison.sample,
                    })
                });
                return Ok(false);
            }
            self.work = self.work.checked_add(spare).ok_or(LIMIT)?;
            self.complete += 1;
            let commit = |digest: &mut Sha256| {
                for value in [left, right, actual.hashes.len()] {
                    digest.update((value as u32).to_be_bytes());
                }
                digest.update(comparison.digest);
            };
            commit(&mut self.digest);
            // These two controls project the previous rule sets across
            // the current roster. Exact historical ID sets use the frames.
            self.single_externs += usize::from(search == 1);
            self.multi_externs += usize::from(search > 1);
            self.link_args += usize::from(args != 0);
            self.link_arg_files += args;
            self.direct_files += direct;
            self.search_files += search;
            if bound.bootstrap.is_none() && !cargo && search == 0 {
                self.prior_wrapper_complete += 1;
                commit(&mut self.prior_wrapper_digest);
                if !paths.primary_has_plus {
                    self.prior_complete += 1;
                    commit(&mut self.prior_digest);
                }
            }
            Ok(true)
        })();
        result.unwrap_or_else(|reason| {
            *self.refusals.entry(reason).or_default() += 1;
            self.first_refusal.get_or_insert((actions, reason));
            false
        })
    }

    pub(super) fn finish(self) -> Value {
        json!({
            "requested":self.requested,"compared":self.compared,"complete":self.complete,
            "refused":self.requested-self.compared,"first_refusal":self.first_refusal,
            "word_counts":self.counts,"first_open":self.first_open,
            "first_open_by_grammar":self.open_kinds,"refusals":self.refusals,
            "env_files":self.env_files,"stdlib_members":self.members,"work_left":self.work,
            "plus_primaries":self.plus_primaries,
            "single_externs":self.single_externs,"multi_externs":self.multi_externs,
            "direct_files":self.direct_files, "search_files":self.search_files,
            "transitive_trees":self.transitive_trees,"link_args":self.link_args,
            "link_arg_files": self.link_arg_files,
            "cargo_wrappers":self.cargo_wrappers, "cargo_links":self.cargo_links,
            "wrapper_differences":self.wrapper_differences,
            "prior_wrapper_complete":self.prior_wrapper_complete,
            "prior_wrapper_sha256":(self.prior_wrapper_complete>0).then(||hex::encode(self.prior_wrapper_digest.finalize())),
            "prior_alphabet_complete":self.prior_complete,
            "prior_alphabet_sha256":(self.prior_complete>0).then(||hex::encode(self.prior_digest.finalize())),
            "complete_frames":self.frames.map(hex::encode),
            "complete_sha256":(self.complete>0).then(||hex::encode(self.digest.finalize())),
        })
    }
}

#[cfg(test)]
mod tests {
    use slug_build_api_v2::ActionOutput;
    use slug_build_api_v2::ActionOutputKind;

    use super::super::super::edges::EdgeAction;
    use super::super::super::inventory::ConfigurationRole;
    use super::super::super::inventory::OutputPath;
    use super::*;
    use crate::runtime::aquery_receipt::rustc_wrapper::StdlibSearchMember;
    use crate::runtime::aquery_receipt::rustc_wrapper::StdlibSearchObservation;

    const WORDS: [&str; 11] = [
        "wrapper",
        "--env-file",
        "env",
        "--",
        "tc/bin/rustc",
        "root.rs",
        "--sysroot=tc",
        "-L",
        "tc/lib",
        "first",
        "second",
    ];

    fn request(change: impl FnOnce(&mut Value)) -> Result<Request, &'static str> {
        request_with(WORDS, [0, 0, 8], change)
    }

    fn request_with(
        words: [&str; 11],
        opened: [usize; 3],
        change: impl FnOnce(&mut Value),
    ) -> Result<Request, &'static str> {
        let packed = words
            .iter()
            .map(|word| hex::encode(hash(word)))
            .collect::<String>();
        let mut wire = json!([[50, packed, [6, 11], [2, 12]]]);
        change(&mut wire);
        let digest = hex::encode(hash("graph"));
        let raw = BTreeMap::from([(
            50,
            (
                50,
                "Rustc".into(),
                "rust_library".into(),
                digest.clone(),
                digest.clone(),
                false,
                (words.len(), digest, 1, hex::encode(hash("--")), opened),
                vec![
                    (0, "wrapper".into(), 13, hex::encode(hash(WORDS[0]))),
                    (4, "compiler".into(), 14, hex::encode(hash(WORDS[4]))),
                ],
            ),
        )]);
        read(wire, &raw)?.remove(&50).ok_or(INVALID)
    }

    fn input(action: usize) -> PackedInputRef {
        InputRef::Produced { action, output: 0 }.pack().unwrap()
    }

    fn bootstrap_fixture(
        link: bool,
        change: impl FnOnce(&mut Value, &mut RustcRawRow),
    ) -> Result<Bound, &'static str> {
        let mut words = vec![
            "script",
            "--",
            "tc/bin/rustc",
            "root.rs",
            "--sysroot=tc",
            "-L",
            "tc/lib",
        ];
        let mut bundle = json!({"bootstrap":[0,13]});
        let mut files = Vec::new();
        if link {
            words.extend(["--extern=dep=bin/libdep.rlib", "-Ldependency=bin"]);
            bundle["extern"] = json!([7, 15, "dep"]);
            files.push((input(5), "bin/libdep.rlib".to_owned()));
        }
        let packed = words
            .iter()
            .map(|word| hex::encode(hash(word)))
            .collect::<String>();
        let mut wire = json!([[50, packed, [4, 11], bundle]]);
        let digest = hex::encode(hash("graph"));
        let n = usize::from(link);
        let mut row = (
            50,
            "Rustc".into(),
            "rust_library".into(),
            digest.clone(),
            digest.clone(),
            false,
            (words.len(), digest.clone(), 1, digest, [n, n, 5]),
            vec![(2, "compiler".into(), 14, hex::encode(hash(words[2])))],
        );
        change(&mut wire, &mut row);
        let raw = BTreeMap::from([(50, row)]);
        read(wire, &raw)?.remove(&50).ok_or(INVALID)?.bind(
            input(1),
            "tc",
            Some((input(3), hash("script"))),
            None,
            Vec::new(),
            &files,
            &mut 20_000,
            |work, record| record(input(2), hash("tc/lib"), work),
        )
    }

    #[test]
    fn bootstrap_capture_requires_a_distinct_script_and_optional_singleton() {
        for link in [false, true] {
            let mut bound = bootstrap_fixture(link, |_, _| {}).unwrap();
            let request = FamilyRequest::Bootstrap { link };
            assert_eq!(bound.reserve(&mut (request.quote() - 1)), None);
            assert_eq!(bound.reserve(&mut request.quote()), Some(request));
            assert_eq!(bound.bootstrap, Some(input(3)));
            assert!(bound.operands.is_empty());
            for bad in [
                json!(null),
                json!([1, 13]),
                json!([0, 0]),
                json!([0, 11]),
                json!([0, 14]),
                json!([0, 50]),
            ] {
                assert!(bootstrap_fixture(link, |w, _| w[0][3]["bootstrap"] = bad).is_err());
            }
            assert!(bootstrap_fixture(link, |w, _| w[0][3]["env"] = Value::Null).is_err());
            assert!(bootstrap_fixture(link, |w, _| w[0][3] = Value::Null).is_err());
            assert!(
                bootstrap_fixture(link, |w, _| {
                    let packed = w[0][1].as_str().unwrap();
                    w[0][1] = json!(format!("{}{}", hex::encode(hash("foreign")), &packed[64..]));
                })
                .is_err()
            );
            assert!(
                bootstrap_fixture(link, |_, row| row
                    .7
                    .insert(0, (0, "wrapper".into(), 13, hex::encode(hash("script")))))
                .is_err()
            );
        }
        assert!(
            bootstrap_fixture(false, |w, _| w[0][3]["extern"] = json!([7, 15, "dep"])).is_err()
        );
        assert!(bootstrap_fixture(true, |w, _| w[0][3] = json!({"bootstrap":[0,13]})).is_err());
        assert!(bootstrap_fixture(true, |w, _| w[0][3]["extern"] = json!([7, 13, "dep"])).is_err());
        assert!(
            bootstrap_fixture(true, |w, _| w[0][3]["extern"] = json!([7, 15, "other"])).is_err()
        );
        assert!(bootstrap_fixture(true, |_, row| row.6.4 = [2, 2, 3]).is_err());
    }

    fn bind(root: &str, env: &str) -> Result<Bound, &'static str> {
        let mut work = 20_000;
        request(|_| {})?.bind(
            input(1),
            root,
            None,
            None,
            vec![(2, input(3), hash(env))],
            &[],
            &mut work,
            |work, record| record(input(2), hash(WORDS[8]), work),
        )
    }

    #[test]
    fn single_extern_requires_a_disjoint_adjacent_pair_and_literal_alias() {
        let mut words = WORDS;
        words[9] = "--extern=_alias9=dir/libother.rlib";
        words[10] = "-Ldependency=dir";
        let read = |opened, binding| request_with(words, opened, |w| w[0][3] = binding);
        let wire = json!({"env":[2,12], "extern":[9,15,"_alias9"]});
        let opened = [1, 1, 6];
        let bind = |name, path: &str| {
            read(opened, json!({"env":[2,12], "extern":[9,15,name]}))?.bind(
                input(1),
                "tc",
                None,
                None,
                vec![(2, input(3), hash("env"))],
                &[(input(6), path.to_owned())],
                &mut 20_000,
                |work, record| record(input(2), hash(WORDS[8]), work),
            )
        };
        let mut bound = bind("_alias9", "dir/libother.rlib").unwrap();
        let mut work = FamilyRequest::SingleExtern.quote();
        assert_eq!(bound.reserve(&mut work), Some(FamilyRequest::SingleExtern));
        assert_eq!(work, 0);
        assert_eq!(bound.settle([0, 0, 0, 8193], &mut work), Err(LIMIT));
        assert!(bind("other", "dir/libother.rlib").is_err());
        assert!(bind("_alias9", "dir/libalias.rlib").is_err());
        assert!(read([0, 0, 8], wire.clone()).is_err());
        assert!(read([1, 2, 5], wire.clone()).is_err());
        for entry in [
            json!([6, 15, "a"]),
            json!([5, 15, "a"]),
            json!([10, 15, "a"]),
            json!([usize::MAX, 15, "a"]),
            json!([9, 50, "a"]),
            json!([9, 13, "a"]),
            json!([9, 0, "a"]),
            json!([9, 15, ""]),
            json!([9, 15, "9foo"]),
            json!([9, 15, "a-b"]),
            json!([9, 15, "x".repeat(257)]),
        ] {
            assert!(read(opened, json!({"env":[2,12],"extern":entry})).is_err());
        }
        for bad in [
            json!(null),
            json!([2, 12]),
            json!({"extern":[9,15,"a"],"env":null}),
            json!({"env":[2,12],"extern":[9,15,"a"],"extra":0}),
        ] {
            assert!(read(opened, bad).is_err());
        }
        words[10] = "-Ldependency=other";
        assert!(
            request_with(words, opened, |w| w[0][3] = wire)
                .unwrap()
                .bind(
                    input(1),
                    "tc",
                    None,
                    None,
                    vec![(2, input(3), hash("env"))],
                    &[(input(6), "dir/libother.rlib".into())],
                    &mut 20_000,
                    |work, record| record(input(2), hash(WORDS[8]), work),
                )
                .is_err()
        );
    }

    #[test]
    fn ordered_capture_checks_shape_roles_and_declared_words() {
        for (slot, value) in [
            (0, json!(51)),
            (1, json!("a".repeat(64))),
            (1, json!("F".repeat(WORDS.len() * 64))),
            (1, json!("1".repeat(WORDS.len() * 64))),
            (2, json!([5, 11])),
            (2, json!([11, 11])),
            (2, json!([6, 0])),
            (3, json!([4, 12])),
            (3, json!([1, 12])),
            (3, json!([2, 0])),
        ] {
            assert!(request(|w| w[0][slot] = value).is_err());
        }
        assert!(bind("another-tc", "env").is_err());
        assert!(bind("tc", "other").is_err());
        let mut bound = bind("tc", "env").unwrap();
        let quote = FamilyRequest::Env.quote();
        let mut work = quote - 1;
        assert!(bound.reserve(&mut work).is_none());
        assert_eq!(work, quote - 1);
        work += 1;
        assert_eq!(bound.reserve(&mut work), Some(FamilyRequest::Env));
        assert_eq!(work, 0);
        assert!(bound.reserve(&mut work).is_none());
        let mut work = RUSTC_FILE_ROLE_VISITS + 100;
        let refused: Result<(), _> = window(&mut work, |left| {
            assert_eq!(*left, RUSTC_FILE_ROLE_VISITS);
            *left -= 37;
            Err(ROLE)
        });
        assert_eq!(refused, Err(ROLE));
        assert_eq!(work, RUSTC_FILE_ROLE_VISITS + 63);
    }

    #[test]
    fn ordered_replay_preserves_large_primaries_and_refuses_overflow() {
        let mut frames = replay_buffer(409).unwrap();
        assert!(replay_buffer(410).is_none());
        assert!(replay_buffer(usize::MAX).is_none());
        for bad in [[8192, 0], [0, usize::MAX]] {
            assert_eq!(replay_frame(&mut frames, 1, bad, &[1; 32]), Err(LIMIT));
            assert!(frames.is_empty());
        }
        for _ in 0..409 {
            replay_frame(&mut frames, 0x89abcdef, [8191, 513], &[42; 32]).unwrap();
        }
        assert_eq!(&frames[..8], &[0x89, 0xab, 0xcd, 0xef, 0x1f, 0xff, 2, 1]);
        assert_eq!(&frames[8..40], &[42; 32]);
        assert_eq!(replay_frame(&mut frames, 1, [0, 0], &[0; 32]), Err(LIMIT));
        assert_eq!(frames.len(), 409 * 40);
    }

    #[test]
    fn ordered_reservations_settle_each_window_only_once() {
        let mut bound = bind("tc", "env").unwrap();
        let mut work = FamilyRequest::Env.quote();
        assert_eq!(bound.settle([1, 1, 0, 0], &mut work), Err(ROLE));
        assert_eq!(bound.reserve(&mut work), Some(FamilyRequest::Env));
        assert_eq!(work, 0);
        bound.settle([3700, 2038, 17, 0], &mut work).unwrap();
        assert_eq!(work, 5755);
        assert_eq!(bound.settle([1, 1, 0, 0], &mut work), Err(ROLE));
        assert_eq!(work, 5755);
        for bad in [
            [4097, 0, 0, 0],
            [0, 2049, 0, 0],
            [0, 0, 8193, 0],
            [0, 0, 0, 1],
            [usize::MAX; 4],
        ] {
            let mut bound = bind("tc", "env").unwrap();
            let mut work = FamilyRequest::Env.quote();
            bound.reserve(&mut work).unwrap();
            assert_eq!(bound.settle(bad, &mut work), Err(LIMIT));
            assert_eq!(work, 0);
        }
        assert_eq!(FamilyRequest::Raw.unused([4096, 0, 0, 0]), Some(4096));
        assert_eq!(FamilyRequest::Raw.unused([0, 1, 0, 0]), None);
        for toml in [false, true] {
            let cargo = FamilyRequest::Cargo { toml };
            assert_eq!(cargo.unused([0, 16384, 0, 0]), Some(16384));
            assert_eq!(cargo.unused([0, 16385, 0, 0]), None);
        }
    }

    fn tree_request(
        env: bool,
        count: usize,
        edit: impl FnOnce(&mut Value, &mut Vec<String>),
    ) -> Result<Bound, &'static str> {
        linked_request(env, count, false, edit)
    }

    fn linked_request(
        env: bool,
        count: usize,
        multi: bool,
        edit: impl FnOnce(&mut Value, &mut Vec<String>),
    ) -> Result<Bound, &'static str> {
        link_fixture(env, count, multi, &[], edit)
    }

    fn link_fixture(
        env: bool,
        count: usize,
        multi: impl Into<FixtureLinks>,
        scripts: &[usize],
        edit: impl FnOnce(&mut Value, &mut Vec<String>),
    ) -> Result<Bound, &'static str> {
        let multi = multi.into();
        let cli = matches!(multi, FixtureLinks::Cli);
        let mut words = vec!["wrapper".to_owned()];
        let mut operands = Vec::new();
        if env {
            words.extend(["--env-file", "env"].map(str::to_owned));
            operands.push((2, input(3), hash("env")));
        }
        let mut args = Vec::new();
        for (i, &action) in scripts.iter().enumerate() {
            let path = format!("bin/script{i}.linksearchpaths");
            let at = words.len() + 1;
            operands.push((
                at,
                InputRef::Produced {
                    action,
                    output: i + 1,
                }
                .pack()?,
                hash(&path),
            ));
            args.push([at, if i < 2 { 90 + i } else { 200 + i }]);
            words.extend(["--arg-file".into(), path]);
        }
        words.extend(
            [
                "--subst",
                "pwd=${pwd}",
                "--subst",
                "exec_root=${exec_root}",
                "--subst",
                "output_base=${output_base}",
            ]
            .map(str::to_owned),
        );
        if cli {
            words.extend(["--subst", "cargo_manifest_dir=bin/app/slug_cli_v2"].map(str::to_owned));
        }
        let mut trees = Vec::new();
        for i in 0..count {
            let dir = format!("bin/tree{i}");
            words.push("--subst".to_owned());
            let at = words.len();
            trees.push((at, 100 + i));
            operands.push((at, input(7 + i), TreeRole::SubstDir.word_hash(&dir)));
            words.push(format!("{dir}={dir}"));
        }
        let mut bundle = json!({"env":env.then_some([2,12]), "trees":trees});
        if cli {
            bundle["cli"] = json!({"root":[191,300], "manifest":86, "files":[301,302]});
        }
        match args.as_slice() {
            [] => {}
            [arg] => bundle["arg"] = json!(arg),
            _ => bundle["args"] = json!(args),
        }
        finish_link_fixture(words, operands, bundle, multi, edit)
    }

    enum FixtureLinks {
        Ordinary(bool),
        Wide(usize, usize),
        Cli,
    }

    impl From<bool> for FixtureLinks {
        fn from(multi: bool) -> Self {
            Self::Ordinary(multi)
        }
    }

    fn finish_link_fixture(
        mut words: Vec<String>,
        operands: Vec<(usize, PackedInputRef, Hash)>,
        mut bundle: Value,
        multi: impl Into<FixtureLinks>,
        edit: impl FnOnce(&mut Value, &mut Vec<String>),
    ) -> Result<Bound, &'static str> {
        words.push("--".into());
        let launch = words.len();
        words
            .extend(["tc/bin/rustc", "root.rs", "--sysroot=tc", "-L", "tc/lib"].map(str::to_owned));
        let multi = multi.into();
        let cli = matches!(multi, FixtureLinks::Cli);
        let mut roles = vec![
            (0, "wrapper".into(), 13, hex::encode(hash("wrapper"))),
            (
                launch,
                "compiler".into(),
                14,
                hex::encode(hash("tc/bin/rustc")),
            ),
        ];
        let binding = if cli {
            words[191] = "bin/app/slug_cli_v2/bootstrap_main.rs".into();
            words.resize(224, "literal".into());
            words[192] = "--crate-name=slug".into();
            words[193] = "--crate-type=bin".into();
            words[194] = "literal".into();
            words[195] = "--out-dir=bin/app/slug_cli_v2".into();
            words[196] = "-L".into();
            words[197] = "tc/lib".into();
            words[202] = "--emit=link=bin/app/slug_cli_v2/slug".into();
            roles.extend([
                (
                    195,
                    "primary_out_dir".into(),
                    50,
                    hex::encode(hash(&words[195])),
                ),
                (202, "emit_link".into(), 50, hex::encode(hash(&words[202]))),
            ]);
            Some((
                Cli {
                    primary: input(0),
                    root: input(60),
                    files: [input(61), input(62)],
                },
                cli_hashes("bin/app/slug_cli_v2/slug", &words[191])?,
            ))
        } else {
            None
        };
        let at = words.len();
        let mut files = Vec::new();
        let opened = match multi {
            FixtureLinks::Wide(..) | FixtureLinks::Cli => {
                let (direct, search) = match multi {
                    FixtureLinks::Wide(d, s) => (d, s),
                    _ => (1, CLI_SEARCH),
                };
                let mut aliases = Vec::new();
                let mut directories = Vec::new();
                for i in (search - direct..search).rev() {
                    let alias = if cli {
                        "slug_cli_v2".to_owned()
                    } else {
                        format!("dep{i}")
                    };
                    words.push(format!("--extern={alias}=bin/{i}/libdep.rlib"));
                    aliases.push((words.len() - 1, 2000 + i, alias));
                }
                for i in 0..search {
                    directories.push((words.len(), 2000 + i));
                    words.push(format!("-Ldependency=bin/{i}"));
                    files.push((input(1000 + i), format!("bin/{i}/libdep.rlib")));
                }
                bundle["externs"] = json!(aliases);
                bundle["search"] = json!(directories);
                if cli {
                    words.push("--sysroot=tc".into());
                }
                [direct, search, at + usize::from(cli) - roles.len() - 1]
            }
            FixtureLinks::Ordinary(multi) => {
                files.push((input(6), "bin/libdep.so".into()));
                words.push("--extern=dep=bin/libdep.so".into());
                let counts = if multi {
                    words.extend(
                        [
                            "--extern=renamed=lib/libother.rlib",
                            "-Ldependency=lib",
                            "-Ldependency=transitive",
                        ]
                        .map(str::to_owned),
                    );
                    files.insert(0, (input(80), "lib/libother.rlib".into()));
                    files.insert(1, (input(81), "transitive/libthird.rlib".into()));
                    bundle["externs"] = json!([[at, 15, "dep"], [at + 1, 16, "renamed"]]);
                    bundle["search"] = json!([[at + 2, 16], [at + 3, 17], [at + 4, 15]]);
                    [2, 3, words.len() - 7]
                } else {
                    bundle["extern"] = json!([at, 15, "dep"]);
                    [1, 1, words.len() - 4]
                };
                words.push("-Ldependency=bin".into());
                counts
            }
        };
        edit(&mut bundle, &mut words);
        let packed = words
            .iter()
            .map(|word| hex::encode(hash(word)))
            .collect::<String>();
        let digest = hex::encode(hash("graph"));
        let raw = BTreeMap::from([(
            50,
            (
                50,
                "Rustc".into(),
                if cli { "rust_binary" } else { "rust_library" }.into(),
                digest.clone(),
                digest.clone(),
                false,
                (words.len(), digest.clone(), 1, digest, opened),
                roles,
            ),
        )]);
        let sysroot = words
            .iter()
            .position(|word| word == "--sysroot=tc")
            .ok_or(INVALID)?;
        let wire = json!([[50, packed, [sysroot, 11], bundle]]);
        read(wire, &raw)?.remove(&50).ok_or(INVALID)?.bind(
            input(1),
            "tc",
            None,
            binding,
            operands,
            &files,
            &mut 20_000,
            |work, record| record(input(2), hash("tc/lib"), work),
        )
    }

    #[test]
    fn envless_singletons_require_explicit_complete_operands() {
        let mut bare = tree_request(false, 0, |_, _| {}).unwrap();
        let request = FamilyRequest::ExternTrees {
            env: false,
            count: 0,
        };
        assert_eq!(bare.reserve(&mut (request.quote() - 1)), None);
        assert_eq!(bare.reserve(&mut request.quote()), Some(request));
        assert!(bare.operands.is_empty());
        assert!(tree_request(true, 0, |_, _| {}).is_err());
        for (multi, direct, search) in [(false, 1, 1), (true, 2, 3)] {
            let mut arg = link_fixture(false, 1, multi, &[7], |_, _| {}).unwrap();
            let request = FamilyRequest::LinkArg {
                env: false,
                count: 1,
                args: 1,
                direct,
                search,
            };
            assert_eq!(arg.reserve(&mut request.quote()), Some(request));
            assert_eq!(arg.operands[0].0, 2);
            assert_eq!(arg.operands[1].0, 10);
            assert!(link_fixture(false, 1, multi, &[8], |_, _| {}).is_err());
            assert!(link_fixture(false, 2, multi, &[7], |_, _| {}).is_err());
            for key in ["env", "trees", "arg"] {
                assert!(
                    link_fixture(false, 1, multi, &[7], |row, _| {
                        row.as_object_mut().unwrap().remove(key);
                    })
                    .is_err()
                );
            }
            assert!(
                link_fixture(false, 1, multi, &[7], |row, _| {
                    let arg = row.as_object_mut().unwrap().remove("arg").unwrap();
                    row["args"] = json!([arg]);
                })
                .is_err()
            );
        }
        for key in ["env", "trees", "extern"] {
            assert!(
                tree_request(false, 0, |row, _| {
                    row.as_object_mut().unwrap().remove(key);
                })
                .is_err()
            );
        }
        for flag in [
            "--env-file",
            "--arg-file",
            "--out-dir",
            "--subst",
            "--extern",
        ] {
            assert!(tree_request(false, 0, |_, words| words.push(flag.into())).is_err());
            assert!(
                link_fixture(false, 1, true, &[7], |_, words| words.push(flag.into())).is_err()
            );
        }
    }

    #[test]
    fn link_arg_requires_the_registered_file_and_its_own_primary_tree() {
        for (multi, direct, search) in [(false, 1, 1), (true, 2, 3)] {
            // The second substitution comes from the producer of the File.
            let mut bound = link_fixture(true, 2, multi, &[8], |_, _| {}).unwrap();
            let request = FamilyRequest::LinkArg {
                env: true,
                args: 1,
                count: 2,
                direct,
                search,
            };
            let mut work = request.quote() - 1;
            assert_eq!(bound.reserve(&mut work), None);
            work += 1;
            assert_eq!(bound.reserve(&mut work), Some(request));
            assert_eq!(work, 0);
            assert!(!cargo_wrapper(&bound.operands));
            assert!(link_fixture(true, 2, multi, &[9], |_, _| {}).is_err());
            assert!(link_fixture(true, 0, multi, &[7], |_, _| {}).is_err());
            assert!(link_fixture(false, 2, multi, &[8], |_, _| {}).is_err());
        }
        for arg in [
            json!(null),
            json!([4, 0]),
            json!([4, 12]),
            json!([4, 15]),
            json!([4, 101]),
            json!([2, 90]),
            json!([6, 90]),
        ] {
            assert!(link_fixture(true, 2, true, &[8], |b, _| b["arg"] = arg).is_err());
        }
        for (pos, word) in [
            (3, "--env-file"),
            (4, "other.linksearchpaths"),
            (7, "--arg-file"),
            (12, "wrong=wrong"),
            (16, "--arg-file"),
        ] {
            assert!(link_fixture(true, 2, true, &[8], |_, w| w[pos] = word.into()).is_err());
        }
        for field in ["arg", "trees", "env"] {
            assert!(
                link_fixture(true, 2, true, &[8], |b, _| {
                    b.as_object_mut().unwrap().remove(field);
                })
                .is_err()
            );
        }
    }

    #[test]
    fn link_arg_pair_keeps_both_files_in_order_and_requires_distinct_producers() {
        for env in [false, true] {
            let first = if env { 4 } else { 2 };
            for (multi, direct, search) in [(false, 1, 1), (true, 2, 3)] {
                // The File order need not match the substitution order.
                let mut bound = link_fixture(env, 5, multi, &[11, 8], |_, _| {}).unwrap();
                let request = FamilyRequest::LinkArg {
                    env,
                    args: 2,
                    count: 5,
                    direct,
                    search,
                };
                let mut work = request.quote();
                assert_eq!(bound.reserve(&mut work), Some(request));
                assert_eq!(work, 0);
                assert!(!cargo_wrapper(&bound.operands));
                let files = link_args(&bound.operands);
                assert_eq!(files.len(), 2);
                for (i, action) in [11, 8].into_iter().enumerate() {
                    assert_eq!(files[i].0, first + 2 * i);
                    assert_eq!(
                        files[i].2,
                        InputRef::Produced {
                            action,
                            output: i + 1
                        }
                        .pack()
                        .unwrap()
                    );
                }
                for scripts in [[7, 7], [7, 9], [9, 8]] {
                    assert!(link_fixture(env, 2, multi, &scripts, |_, _| {}).is_err());
                }
                assert!(link_fixture(env, 1, multi, &[7, 8], |_, _| {}).is_err());
            }
            for args in [
                json!(null),
                json!([[first, 90]]),
                json!([[first, 90], [first + 2, 91], [first + 4, 92]]),
                json!([[first + 2, 91], [first, 90]]),
                json!([[first, 90], [first + 2, 90]]),
                json!([[first, 0], [first + 2, 91]]),
                json!([[first, 90], [first + 2, 100]]),
                json!([[first, 90], [first + 2, 16]]),
            ] {
                assert!(link_fixture(env, 2, true, &[7, 8], |b, _| b["args"] = args).is_err());
            }
            assert!(link_fixture(env, 2, true, &[7, 8], |b, _| b["arg"] = json!([4, 90])).is_err());
            assert!(link_fixture(env, 2, true, &[7, 8], |_, w| w.swap(first, first + 2)).is_err());
            for pos in [first - 1, first + 1, first + 3, first + 10] {
                assert!(
                    link_fixture(env, 2, true, &[7, 8], |_, w| w[pos] = "--env-file".into())
                        .is_err()
                );
            }
        }
    }

    #[test]
    fn link_arg_series_checks_all_producers_and_keeps_the_wrapper_limit() {
        for env in [false, true] {
            for size in [3, 4, 5, 7, MAX_FILES, MAX_FILES + 1] {
                let scripts = (7..7 + size).rev().collect::<Vec<_>>();
                let result = link_fixture(env, size, true, &scripts, |_, _| {});
                if size > MAX_FILES {
                    assert!(result.is_err());
                    continue;
                }
                let mut bound = result.unwrap();
                let expected = FamilyRequest::LinkArg {
                    env,
                    args: size as u8,
                    count: size as u8,
                    direct: 2,
                    search: 3,
                };
                assert_eq!(bound.reserve(&mut expected.quote()), Some(expected));
                let files = link_args(&bound.operands);
                assert_eq!(files.len(), size);
                for (i, &action) in scripts.iter().enumerate() {
                    assert_eq!(files[i].0, 2 * (i + 1 + usize::from(env)));
                    assert_eq!(
                        files[i].2,
                        InputRef::Produced {
                            action,
                            output: i + 1
                        }
                        .pack()
                        .unwrap()
                    );
                }
                let mut repeated = scripts;
                repeated[size - 1] = repeated[0];
                assert!(link_fixture(env, size, true, &repeated, |_, _| {}).is_err());
            }
            let scripts = [11, 7, 10];
            assert!(link_fixture(env, 5, true, &scripts, |_, _| {}).is_ok());
            for edit in 0..5 {
                assert!(
                    link_fixture(env, 5, true, &scripts, |b, w| {
                        let first = if env { 4 } else { 2 };
                        match edit {
                            0 => b["args"][2][1] = json!(90),
                            1 => b["args"][2][0] = json!(first + 6),
                            2 => w.swap(first, first + 4),
                            3 => w[first + 3] = "--subst".into(),
                            _ => {
                                b["args"].as_array_mut().unwrap().pop();
                            }
                        }
                    })
                    .is_err()
                );
            }
        }
    }

    #[test]
    fn wide_links_require_bounded_complete_argument_and_search_batches() {
        use FixtureLinks::Wide;
        for (direct, search, args, trees) in [(1, 65, 3, 3), (32, 213, 32, 64)] {
            let scripts = (7..7 + args).rev().collect::<Vec<_>>();
            for env in [false, true] {
                let mut bound =
                    link_fixture(env, trees, Wide(direct, search), &scripts, |_, _| {}).unwrap();
                assert!(!extends_wrapper_limit(&bound.operands));
                let request = FamilyRequest::LinkArg {
                    env,
                    args: args as u8,
                    count: trees as u8,
                    direct: direct as u8,
                    search: search as u16,
                };
                assert_eq!(bound.reserve(&mut (request.quote() - 1)), None);
                assert_eq!(bound.reserve(&mut request.quote()), Some(request));
            }
        }
        for (direct, search, args, trees) in [
            (1, 65, 0, 4),
            (1, 65, 2, 4),
            (1, 65, 3, 2),
            (1, 65, 33, 33),
            (1, 65, 3, 65),
            (0, 65, 3, 3),
            (33, 65, 3, 3),
            (1, 214, 3, 3),
        ] {
            let scripts = (7..7 + args).collect::<Vec<_>>();
            assert!(link_fixture(true, trees, Wide(direct, search), &scripts, |_, _| {}).is_err());
        }
        for scripts in [[7, 8, 7], [7, 8, 10]] {
            assert!(link_fixture(false, 3, Wide(3, 65), &scripts, |_, _| {}).is_err());
        }
        for change in 0..5 {
            assert!(
                link_fixture(false, 3, Wide(3, 65), &[7, 8, 9], |row, words| {
                    match change {
                        0 => row["search"][64][1] = json!(2000),
                        1 => row["search"][64][1] = json!(100),
                        2 => row["externs"][2][1] = json!(2064),
                        3 => row["externs"][2][2] = json!("dep64"),
                        _ => *words.last_mut().unwrap() = "-Ldependency=bin/0".into(),
                    }
                })
                .is_err()
            );
        }
    }

    #[test]
    fn long_search_requires_envless_arguments_beyond_the_prior_wrapper_limit() {
        use FixtureLinks::Wide;
        for (direct, search, args, trees) in [
            (1, 214, 33, 33),
            (37, 255, 37, 49),
            (40, 256, 39, 51),
            (43, 283, 39, 64),
        ] {
            let scripts = (7..7 + args).rev().collect::<Vec<_>>();
            let mut bound =
                link_fixture(false, trees, Wide(direct, search), &scripts, |_, _| {}).unwrap();
            let request = FamilyRequest::LinkArg {
                env: false,
                count: trees as u8,
                args: args as u8,
                direct: direct as u8,
                search: search as u16,
            };
            assert!(extends_wrapper_limit(&bound.operands));
            assert_eq!(bound.reserve(&mut (request.quote() - 1)), None);
            assert_eq!(bound.reserve(&mut request.quote()), Some(request));
            assert_eq!(bound.link.as_ref().unwrap().search.len(), search);
            assert!(link_fixture(true, trees, Wide(direct, search), &scripts, |_, _| {}).is_err());
        }
        for (direct, search, args, trees) in [
            (1, 213, 33, 33),
            (1, 214, 32, 33),
            (1, 214, 40, 40),
            (1, 214, 39, 38),
            (1, 214, 39, 65),
            (0, 214, 33, 33),
            (44, 214, 33, 33),
            (43, 284, 39, 51),
        ] {
            let scripts = (7..7 + args).collect::<Vec<_>>();
            assert!(link_fixture(false, trees, Wide(direct, search), &scripts, |_, _| {}).is_err());
        }
        assert!(varied_local_link_fixture(29, Wide(2, 214), false, 6, |_, _| {}).is_err());
        let scripts = (7..46).collect::<Vec<_>>();
        for change in 0..5 {
            assert!(
                link_fixture(false, 51, Wide(43, 283), &scripts, |row, words| {
                    match change {
                        0 => {
                            row.as_object_mut().unwrap().remove("env");
                        }
                        1 => row["args"][38][1] = row["args"][0][1].clone(),
                        2 => row["search"][282][1] = row["search"][0][1].clone(),
                        3 => row["externs"][42][1] = row["externs"][0][1].clone(),
                        _ => *words.last_mut().unwrap() = "-Ldependency=bin/0".into(),
                    }
                })
                .is_err()
            );
        }
    }

    #[test]
    fn cli_capture_requires_the_exact_extra_substitution_root_and_files() {
        let scripts = (7..46).collect::<Vec<_>>();
        let capture = |change| {
            link_fixture(
                false,
                51,
                FixtureLinks::Cli,
                &scripts,
                |row, words| match change {
                    0 => (),
                    1 => {
                        row.as_object_mut().unwrap().remove("cli");
                    }
                    2 => row["cli"]["root"][0] = json!(190),
                    3 => row["cli"]["files"][0] = json!(302),
                    4 => row["cli"]["files"][1] = row["search"][0][1].clone(),
                    5 => row["cli"]["root"][1] = row["args"][0][1].clone(),
                    6 => row["cli"]["manifest"] = json!(88),
                    7 => row["cli"]["extra"] = json!(1),
                    8 => row["trees"][0][0] = json!(86),
                    9 => words[85] = "--other".into(),
                    10 => words[86] = "cargo_manifest_dir=other".into(),
                    11 => words[191] = "other.rs".into(),
                    12 => row["externs"][0][2] = json!("other"),
                    13 => words[192] = "--crate-name=foreign".into(),
                    14 => words[193] = "--crate-type=rlib".into(),
                    15 => words.swap(223, 509),
                    16 => {
                        // Shift the otherwise coherent link block by one.
                        row["externs"][0][0] = json!(223);
                        for (i, search) in
                            row["search"].as_array_mut().unwrap().iter_mut().enumerate()
                        {
                            search[0] = json!(224 + i);
                        }
                        words[223..509].rotate_left(1);
                    }
                    17 => words[223] = "--extern".into(),
                    _ => words.push("extra".into()),
                },
            )
        };
        let mut bound = capture(0).unwrap();
        assert_eq!(
            bound.reserve(&mut FamilyRequest::Cli.quote()),
            Some(FamilyRequest::Cli)
        );
        assert!(extends_wrapper_limit(&bound.operands));
        assert_eq!(bound.operands[39].0, 88);
        for change in 1..=18 {
            assert!(capture(change).is_err(), "mutation {change}");
        }
        assert!(cli_hashes("bin/app/slug_cli_v2/slug", "other/bootstrap_main.rs").is_err());
        assert!(cli_hashes("bin/app/slug_cli_v2/slug", "bin/app/slug_cli_v2/main.rs").is_err());
    }

    #[test]
    fn cli_pair_checks_source_and_both_compile_data_configurations() {
        let root = crate::runtime::configured_output::test_root();
        let outputs = [
            "app/slug_cli_v2/slug",
            "app/slug_cli_v2/bootstrap_main.rs",
            "helper",
            "worker",
            "lib.rlib",
        ]
        .map(|path| ActionOutput::new(root.clone(), path, ActionOutputKind::File));
        let slot = |i| ArtifactSlot {
            producer: i,
            output: &outputs[i],
        };
        let paths = CliPaths {
            primary: slot(0),
            root: slot(1),
            files: [slot(2), slot(3)],
        };
        let graph = || EdgeGraph {
            actions: [
                rustc_crate_root::OWNER,
                rustc_crate_root::OWNER,
                "@@//app/slug_repository_helper_v2:repository_helper_image",
                "@@//app/slug_reapi_v2/worker:native_support_worker",
                "@@//app/slug_cli_v2:slug_cli_v2",
            ]
            .into_iter()
            .enumerate()
            .map(|(i, owner)| EdgeAction {
                owner: owner.into(),
                owner_id: if i == 1 { 0 } else { i },
                config_id: if i == 2 { 9 } else { 3 },
                role: ConfigurationRole::Target,
                family: if i == 1 { "Symlink" } else { "Rustc" }.into(),
                outputs: vec![OutputPath::Bin(outputs[i].root_relative_path().into())],
                solib_portable_output: None,
                inputs: Some(if i == 0 {
                    (1..5).map(input).collect()
                } else {
                    Box::default()
                }),
                source_inputs: if i == 1 {
                    vec![0].into()
                } else {
                    Box::default()
                },
                source_symlink: None,
                repeated: 0,
            })
            .collect(),
            source_paths: vec!["app/slug_cli_v2/bootstrap_main.rs".into()],
            source_visits: 0,
        };
        let cli = Cli {
            primary: input(0),
            root: input(1),
            files: [input(2), input(3)],
        };
        let links = Links {
            direct: vec![(224, input(4), "slug_cli_v2".into())],
            search: vec![(225, input(4))],
        };
        let mut hashes = vec![[0; 32]; 510];
        let [source, parent] = cli_hashes(outputs[0].path(), outputs[1].path()).unwrap();
        hashes[191] = source;
        hashes[86] = parent;
        let mut words = LogicalWords {
            hashes,
            raw_sha256: [0; 32],
            primary_roles: Vec::new(),
            grammar: None,
        };
        let check = |a: &EdgeGraph, b: &EdgeGraph, words: &LogicalWords, mut work| {
            let mut roles = Vec::new();
            let data = pair_cli(
                (a, b, &[0, 1, 2, 3, 4]),
                [0, 0],
                cli,
                &paths,
                &links,
                words,
                &mut roles,
                &mut work,
            )?;
            assert_eq!(data, [(input(2), input(2)), (input(3), input(3))]);
            assert_eq!(roles.len(), 2);
            assert_eq!(roles[0].position, 191);
            assert_eq!(roles[1].position, 86);
            Ok::<_, &'static str>(work)
        };
        let good = graph();
        let cost = 4096 - check(&good, &good, &words, 4096).unwrap();
        assert_eq!(check(&good, &good, &words, cost), Ok(0));
        assert_eq!(check(&good, &good, &words, cost - 1), Err(LIMIT));
        for change in 0..7 {
            let mut bad = graph();
            match change {
                0 => bad.actions[2].config_id = 3,
                1 => bad.actions[3].config_id = 9,
                2 => bad.actions[3].role = ConfigurationRole::Exec,
                3 => bad.source_paths[0].push('x'),
                4 => bad.actions[0].inputs = Some((2..5).map(input).collect()),
                5 => bad.actions[4].owner.push('x'),
                _ => bad.actions[2].owner.push('x'),
            }
            assert!(check(&bad, &good, &words, cost).is_err());
            assert!(check(&good, &bad, &words, cost).is_err());
        }
        words.hashes[86] = source;
        assert!(check(&good, &good, &words, cost).is_err());
    }

    #[test]
    fn wide_cargo_accepts_only_script_env_and_bounds_extra_transitive_trees() {
        use FixtureLinks::Wide;
        for (deps, extra) in [(0, 0), (0, 35), (29, 0), (29, 6)] {
            let mut bound =
                varied_local_link_fixture(deps, Wide(2, 213), false, extra, |_, _| {}).unwrap();
            assert!(!extends_wrapper_limit(&bound.operands));
            let request = FamilyRequest::CargoLinks {
                toml: false,
                trees: (deps + 1 + extra) as u8,
                args: (deps + 3) as u8,
                direct: 2,
                search: 213,
            };
            assert_eq!(cargo_directory(&bound.operands), Some(deps + 4));
            assert_eq!(bound.reserve(&mut request.quote()), Some(request));
        }
        for (deps, extra, toml, search) in [
            (0, 0, true, 65),
            (0, 36, false, 65),
            (29, 7, false, 213),
            (30, 0, false, 213),
            (0, 3, false, 64),
        ] {
            assert!(
                varied_local_link_fixture(deps, Wide(2, search), toml, extra, |_, _| {}).is_err()
            );
        }
    }

    #[test]
    fn wide_pair_uses_both_complete_rosters_and_exact_direct_backing() {
        let root = crate::runtime::configured_output::test_root();
        let output = |i| {
            ActionOutput::new(
                root.clone(),
                format!("bin/{i}/lib.rlib"),
                ActionOutputKind::File,
            )
        };
        let outputs = (0..67).map(output).collect::<Vec<_>>();
        let graph = || EdgeGraph {
            actions: outputs
                .iter()
                .enumerate()
                .map(|(i, file)| EdgeAction {
                    owner: "@@//:crate".into(),
                    owner_id: i,
                    config_id: 1,
                    role: ConfigurationRole::Target,
                    family: "Rustc".into(),
                    outputs: vec![OutputPath::Bin(file.root_relative_path().into())],
                    solib_portable_output: None,
                    inputs: (i == 0).then(|| (1..67).map(input).collect()),
                    source_inputs: Box::default(),
                    source_symlink: None,
                    repeated: 0,
                })
                .collect(),
            source_paths: Vec::new(),
            source_visits: 0,
        };
        let links = Links {
            direct: vec![(4, input(66), "a".into()), (5, input(2), "b".into())],
            search: (2..67).map(|i| (i + 4, input(i))).collect(),
        };
        let wrapper = RustcRole {
            position: 0,
            role: 0,
            producer: 1,
            slot: 0,
        };
        let affixes = ["--extern=a=".to_owned(), "--extern=b=".to_owned()];
        let file = |i| ArtifactSlot {
            producer: i,
            output: &outputs[i],
        };
        let same_spelling = output(66);
        let compare = |left: &EdgeGraph, right: &EdgeGraph, wrong_backing: bool, mut work| {
            let mut observed = FamilyLinks {
                direct: vec![(4, "a".into(), file(66)), (5, "b".into(), file(2))],
                search: (2..67).map(|i| (i + 4, file(i))).collect(),
            };
            if wrong_backing {
                observed.direct[0].2.output = &same_spelling;
            }
            let mut paired = Vec::new();
            links.pair(
                (left, right, &(0..67).collect::<Vec<_>>()),
                [0, 0],
                Some(&wrapper),
                true,
                None,
                observed,
                &affixes,
                &mut paired,
                &mut work,
            )?;
            assert_eq!(paired.len(), 67);
            assert_eq!(paired[65].identity, paired[64].identity);
            assert_eq!(paired[66].identity, paired[0].identity);
            Ok::<_, &'static str>(work)
        };
        let good = graph();
        let exact = 8 * 67 + 2 * 66;
        assert_eq!(compare(&good, &good, false, exact), Ok(0));
        assert_eq!(compare(&good, &good, false, exact - 1), Err(LIMIT));
        assert_eq!(compare(&good, &good, true, exact), Err(ROLE));
        let mut bad = graph();
        bad.actions[0].inputs = Some((1..67).filter(|&i| i != 42).map(input).collect());
        assert_eq!(compare(&good, &bad, false, exact), Err(ROLE));
        assert_eq!(compare(&bad, &good, false, exact), Err(ROLE));
        let mut bad = graph();
        bad.actions[41].family = "RustcMetadata".into();
        assert_eq!(compare(&good, &bad, false, exact), Err(ROLE));
        assert_eq!(compare(&bad, &good, false, exact), Err(ROLE));
    }

    #[test]
    fn multi_extern_binds_independent_orders_and_exact_file_subset() {
        for (env, count) in [(false, 0), (true, 0), (false, 2), (true, 2)] {
            let mut bound = linked_request(env, count, true, |_, _| {}).unwrap();
            let request = FamilyRequest::MultiExtern {
                env,
                count: count as u8,
                direct: 2,
                search: 3,
            };
            let mut work = request.quote();
            assert_eq!(bound.reserve(&mut work), Some(request));
            assert_eq!(work, 0);
            let links = bound.link.unwrap();
            assert_eq!(
                links.direct.iter().map(|v| v.1).collect::<Vec<_>>(),
                [input(6), input(80)]
            );
            assert_eq!(
                links.search.iter().map(|v| v.1).collect::<Vec<_>>(),
                [input(80), input(81), input(6)]
            );
        }
        for (field, index, part, value) in [
            ("externs", 0, 0, json!(usize::MAX)),
            ("externs", 1, 0, json!(15)),
            ("externs", 0, 1, json!(16)),
            ("externs", 1, 1, json!(18)),
            ("externs", 1, 2, json!("dep")),
            ("externs", 1, 2, json!("other")),
            ("search", 0, 0, json!(16)),
            ("search", 1, 1, json!(15)),
            ("search", 1, 1, json!(13)),
            ("search", 2, 1, json!(0)),
        ] {
            assert!(linked_request(false, 0, true, |b, _| b[field][index][part] = value).is_err());
        }
        for field in ["env", "trees", "externs", "search"] {
            assert!(
                linked_request(false, 0, true, |b, _| {
                    b.as_object_mut().unwrap().remove(field);
                })
                .is_err()
            );
        }
        for pos in [2, 13, 14, 15, 16, 17] {
            assert!(linked_request(false, 0, true, |_, w| w[pos] = "wrong".into()).is_err());
        }
        assert!(linked_request(false, 0, true, |_, w| w.swap(15, 16)).is_err());
    }

    #[test]
    fn transitive_substitutions_require_the_complete_ordered_prefix() {
        for env in [false, true] {
            let first = if env { 10 } else { 8 };
            for count in [1, 2, 8 - usize::from(env), MAX_TREE_ROLES] {
                let mut bound = tree_request(env, count, |_, _| {}).unwrap();
                assert!(!cargo_wrapper(&bound.operands));
                let request = FamilyRequest::ExternTrees {
                    env,
                    count: count as u8,
                };
                let mut work = request.quote() - 1;
                assert_eq!(bound.reserve(&mut work), None);
                work += 1;
                assert_eq!(bound.reserve(&mut work), Some(request));
                assert_eq!(work, 0);
            }
            assert!(tree_request(env, MAX_TREE_ROLES + 1, |_, _| {}).is_err());
            for i in 1..first + 3 {
                assert!(tree_request(env, 2, |_, words| words[i] = "wrong".into()).is_err());
            }
            for replacement in ["bin/tree0=other", "other=bin/tree0", "bin/tree0=bin/tree0="] {
                assert!(
                    tree_request(env, 2, |_, words| words[first] = replacement.into()).is_err()
                );
            }
            for bad in [
                json!(null),
                json!([]),
                json!([[first, 100]]),
                json!([[first, 100], [first + 2, 100]]),
                json!([[first + 2, 101], [first, 100]]),
                json!([[first, 0], [first + 2, 101]]),
                json!([[first, 15], [first + 2, 101]]),
                json!([[usize::MAX, 100], [first + 2, 101]]),
            ] {
                assert!(tree_request(env, 2, |bundle, _| bundle["trees"] = bad).is_err());
            }
            assert!(
                tree_request(env, 2, |bundle, _| {
                    bundle.as_object_mut().unwrap().remove("env");
                })
                .is_err()
            );
        }
    }

    fn local_link_fixture(
        deps: usize,
        multi: bool,
        edit: impl FnOnce(&mut Value, &mut Vec<String>),
    ) -> Result<Bound, &'static str> {
        varied_local_link_fixture(deps, multi, true, 0, edit)
    }

    fn varied_local_link_fixture(
        deps: usize,
        multi: impl Into<FixtureLinks>,
        toml: bool,
        extra: usize,
        edit: impl FnOnce(&mut Value, &mut Vec<String>),
    ) -> Result<Bound, &'static str> {
        let mut words = vec!["wrapper".to_owned()];
        let mut rows = Vec::new();
        let mut operands = Vec::new();
        let mut push = |flag: &str, path: String, id: u32, action, output| {
            let at = words.len() + 1;
            let file = InputRef::Produced { action, output }.pack().unwrap();
            operands.push((at, file, hash(&path)));
            rows.push((at, id));
            words.extend([flag.to_owned(), path]);
        };
        if toml {
            push("--env-file", "toml".into(), 20, 3, 0);
        }
        push("--env-file", "local.env".into(), 21, 4, 1);
        for i in 0..deps {
            push(
                "--arg-file",
                format!("dep{i}.linksearchpaths"),
                100 + i as u32,
                10 + i,
                1,
            );
        }
        for (i, suffix) in ["linksearchpaths", "flags", "linkflags"]
            .into_iter()
            .enumerate()
        {
            push(
                "--arg-file",
                format!("local.{suffix}"),
                22 + i as u32,
                4,
                2 + i,
            );
        }
        words.extend(
            [
                "--subst",
                "pwd=${pwd}",
                "--subst",
                "exec_root=${exec_root}",
                "--subst",
                "output_base=${output_base}",
            ]
            .map(str::to_owned),
        );
        let mut tree = |role: TreeRole, path: &str, id, action| {
            let at = words.len() + 1;
            rows.push((at, id));
            operands.push((at, input(action), role.word_hash(path)));
            let word = if role == TreeRole::OutDir {
                path.to_owned()
            } else {
                format!("{path}={path}")
            };
            words.extend([role.flag().to_owned(), word]);
        };
        tree(TreeRole::OutDir, "local", 30, 4);
        for i in 0..extra {
            tree(
                TreeRole::SubstDir,
                &format!("extra{i}"),
                300 + i as u32,
                60 + i,
            );
        }
        tree(TreeRole::SubstDir, "local", 30, 4);
        for i in (0..deps).rev() {
            tree(
                TreeRole::SubstDir,
                &format!("dep{i}"),
                200 + i as u32,
                10 + i,
            );
        }
        tree(TreeRole::SubstDir, "local", 30, 4);
        finish_link_fixture(words, operands, json!({"cargo":rows}), multi, edit)
    }

    #[test]
    fn local_links_keep_the_complete_cargo_prefix_and_mapper_ranges() {
        for (multi, direct, search) in [(false, 1, 1), (true, 2, 3)] {
            for deps in [0, 1, 2, 3, 4, MAX_FILES - 3] {
                let mut bound = local_link_fixture(deps, multi, |_, _| {}).unwrap();
                let request = FamilyRequest::CargoLinks {
                    toml: true,
                    trees: (deps + 1) as u8,
                    args: (deps + 3) as u8,
                    direct,
                    search,
                };
                assert!(bound.reserve(&mut (request.quote() - 1)).is_none());
                assert_eq!(bound.reserve(&mut request.quote()), Some(request));
                assert_eq!(cargo_directory(&bound.operands), Some(deps + 5));
                assert_eq!(link_args(&bound.operands).len(), deps + 3);
                assert_eq!(
                    bound
                        .operands
                        .iter()
                        .filter(|(_, _, file)| *file == input(4))
                        .count(),
                    3
                );
            }
        }
        assert!(local_link_fixture(MAX_FILES - 2, true, |_, _| {}).is_err());
        for change in 0..9 {
            assert!(
                local_link_fixture(2, true, |bundle, words| {
                    match change {
                        0 => bundle["env"] = Value::Null,
                        1 => bundle["cargo"][2][0] = json!(8),
                        2 => bundle["cargo"][3][1] = json!(100),
                        3 => bundle["cargo"][9][1] = json!(30),
                        4 => bundle["cargo"][11][1] = json!(201),
                        5 => words[16] = "pwd=bad".into(),
                        6 => words.swap(6, 10),
                        7 => words[21] = "--subst".into(),
                        _ => words.push("--arg-file".into()),
                    }
                })
                .is_err()
            );
        }
    }

    #[test]
    fn linked_cargo_counts_extra_trees_independently_of_the_env_and_arguments() {
        for toml in [true, false] {
            let envs = 1 + usize::from(toml);
            for deps in [0, 1, 2, MAX_FILES - 3] {
                for extra in 0..=2 {
                    let mut bound =
                        varied_local_link_fixture(deps, true, toml, extra, |_, _| {}).unwrap();
                    let request = FamilyRequest::CargoLinks {
                        toml,
                        trees: (deps + extra + 1) as u8,
                        args: (deps + 3) as u8,
                        direct: 2,
                        search: 3,
                    };
                    assert_eq!(bound.reserve(&mut request.quote()), Some(request));
                    assert_eq!(cargo_envs(&bound.operands), envs);
                    let out = cargo_directory(&bound.operands).unwrap();
                    assert_eq!(out, envs + deps + 3);
                    assert_eq!(bound.operands[out + extra + 1].2, input(4));
                    for i in 0..extra {
                        assert_eq!(bound.operands[out + 1 + i].2, input(60 + i));
                    }
                    if extra == 2 {
                        let mut wrong = bound.operands;
                        wrong[out + 2].2 = input(60);
                        assert!(bind_local_cargo(&wrong, out, &mut 200).is_err());
                    }
                }
            }
            assert!(varied_local_link_fixture(0, false, toml, 3, |_, _| {}).is_err());
            for mutation in 0..5 {
                assert!(
                    varied_local_link_fixture(1, true, toml, 2, |row, words| {
                        let out = envs + 4;
                        match mutation {
                            0 => row["cargo"][out + 2][1] = json!(300),
                            1 => row["cargo"][out + 1][1] = json!(30),
                            2 => row["cargo"][out + 1][0] = json!(2),
                            3 => words[2 * envs - 1] = "--arg-file".into(),
                            _ => words[2 * out + 7] = "--subst".into(),
                        }
                    })
                    .is_err()
                );
            }
            assert!(
                varied_local_link_fixture(0, false, toml, 1, |row, words| {
                    // The unlinked grammar still has exactly one distinct tree.
                    let launch = words.iter().position(|word| word == "--").unwrap() + 1;
                    let hashes = words.iter().map(|word| hash(word)).collect::<Vec<_>>();
                    assert!(wrapper_operands(Some(row["cargo"].clone()), launch, &hashes).is_err());
                })
                .is_ok()
            );
        }
    }

    #[test]
    fn linked_proc_macro_pair_is_literal_qualified_and_immediately_after_search() {
        let marker = |row: &mut Value, words: &mut Vec<String>| {
            let launch = words.iter().position(|word| word == "--").unwrap() + 1;
            words.splice(
                launch + 2..launch + 2,
                [
                    "--crate-name=p",
                    "--crate-type=proc-macro",
                    "--edition=2021",
                ]
                .map(str::to_owned),
            );
            for key in ["search", "externs"] {
                for role in row[key].as_array_mut().unwrap() {
                    role[0] = json!(role[0].as_u64().unwrap() + 3);
                }
            }
            words.extend(["--extern", "proc_macro"].map(str::to_owned));
        };
        let cargo = varied_local_link_fixture(3, true, true, 0, marker).unwrap();
        let script = link_fixture(false, 1, true, &[7], marker).unwrap();
        for bound in [cargo, script] {
            let link = bound.link.unwrap();
            assert_eq!(link.search.last().unwrap().0 + 3, bound.words.hashes.len());
            assert_eq!(link.direct.len(), 2);
        }
        assert!(varied_local_link_fixture(0, true, false, 1, marker).is_err());
        for change in 0..11 {
            assert!(
                link_fixture(false, 1, true, &[7], |row, words| {
                    marker(row, words);
                    let launch = words.iter().position(|word| word == "--").unwrap() + 1;
                    let at = words.len() - 2;
                    match change {
                        0 => words[launch + 3] = "--crate-type=rlib".into(),
                        1 => words[launch + 4] = "--edition=2015".into(),
                        2 => words[at + 1] = "other".into(),
                        3 => words.insert(at, "gap".into()),
                        4 => words.extend(["--extern", "proc_macro"].map(str::to_owned)),
                        5 => words.push("--edition=2024".into()),
                        6 => words.push("--crate-type=proc-macro".into()),
                        7 => words[at] = "--other".into(),
                        8 => words.push("--crate-type=rlib".into()),
                        9 => words.truncate(at),
                        _ => {
                            words.pop();
                        }
                    }
                })
                .is_err()
            );
        }
    }

    #[test]
    fn local_links_reject_misbound_script_slots_and_missing_trees() {
        let valid = local_link_fixture(2, true, |_, _| {}).unwrap().operands;
        let out = cargo_directory(&valid).unwrap();
        // Only the two substitutions may reuse the OUT_DIR slot.
        for i in [1, 4, 5, 6, 7, 8, 11] {
            let mut rows = valid.clone();
            rows[i].2 = input(90);
            assert!(bind_local_cargo(&rows, out, &mut 100).is_err());
        }
        let mut rows = valid.clone();
        rows[5].2 = rows[6].2;
        assert!(bind_local_cargo(&rows, out, &mut 100).is_err());
        let mut work = 2 * valid.len();
        assert!(bind_local_cargo(&valid, out, &mut (work - 1)).is_err());
        bind_local_cargo(&valid, out, &mut work).unwrap();
        assert_eq!(work, 0);
    }

    #[test]
    fn cargo_wrapper_requires_the_entire_ordered_prefix() {
        let words = [
            "wrapper",
            "--env-file",
            "toml",
            "--env-file",
            "env",
            "--arg-file",
            "search",
            "--arg-file",
            "flags",
            "--arg-file",
            "link",
            "--subst",
            "pwd=${pwd}",
            "--subst",
            "exec_root=${exec_root}",
            "--subst",
            "output_base=${output_base}",
            "--out-dir",
            "dir",
            "--subst",
            "dir=dir",
            "--subst",
            "dir=dir",
            "--",
            "rustc",
        ]
        .map(hash);
        let wire = json!([
            [2, 1],
            [4, 2],
            [6, 3],
            [8, 4],
            [10, 5],
            [18, 6],
            [20, 6],
            [22, 6]
        ]);
        let got = wrapper_operands(Some(wire.clone()), 24, &words).unwrap();
        assert_eq!(got.len(), 8);
        assert_eq!(got[7], (22, WrapperOperand::Tree(TreeRole::SubstDir), 6));
        let mut script_words = words.to_vec();
        script_words.drain(1..3);
        let script = json!([[2, 2], [4, 3], [6, 4], [8, 5], [16, 6], [18, 6], [20, 6]]);
        let short = wrapper_operands(Some(script.clone()), 22, &script_words).unwrap();
        assert_eq!(cargo_directory(&short), Some(4));
        assert_eq!(
            short,
            got[1..]
                .iter()
                .map(|&(at, kind, id)| (at - 2, kind, id))
                .collect::<Vec<_>>()
        );
        assert_eq!(
            cargo_operands(script.clone(), 22, &script_words, 1).unwrap(),
            short
        );
        assert!(wrapper_operands(Some(script.clone()), 24, &script_words).is_err());
        for (i, entry) in [(0, json!([4, 2])), (1, json!([4, 2])), (5, json!([18, 7]))] {
            let mut changed = script.clone();
            changed[i] = entry;
            assert!(wrapper_operands(Some(changed), 22, &script_words).is_err());
        }
        for i in (1..21).step_by(2).chain([10, 12, 14]) {
            let mut changed = script_words.clone();
            changed[i] = hash("other");
            assert!(wrapper_operands(Some(script.clone()), 22, &changed).is_err());
        }
        script_words.push(hash("--extern"));
        assert!(wrapper_operands(Some(script), 22, &script_words).is_err());
        assert!(wrapper_operands(None, 24, &words).unwrap().is_empty());
        assert!(wrapper_operands(Some(json!([2, 1])), 24, &words).is_err());
        assert!(wrapper_operands(Some(wire.clone()), 22, &words).is_err());
        for (i, entry) in [
            (0, json!([2, 0])),
            (1, json!([4, 1])),
            (3, json!([6, 4])),
            (5, json!([18, 3])),
            (6, json!([20, 5])),
            (7, json!([22, 7])),
        ] {
            let mut changed = wire.clone();
            changed[i] = entry;
            assert!(wrapper_operands(Some(changed), 24, &words).is_err());
        }
        for i in (1..23).step_by(2).chain([12, 14, 16]) {
            let mut changed = words;
            changed[i] = hash("other");
            assert!(wrapper_operands(Some(wire.clone()), 24, &changed).is_err());
        }
        for (key, value) in [("dir", "other"), ("other", "dir")] {
            assert_ne!(
                TreeRole::SubstDir.word_hash("dir"),
                hash(&format!("{key}={value}"))
            );
        }
    }

    #[test]
    fn cargo_wrapper_pairs_every_output_and_repeated_directory_by_slot() {
        let root = crate::runtime::configured_output::test_root();
        let outputs = ["dir", "env", "flags", "link", "search", "toml"].map(|path| {
            ActionOutput::new(
                root.clone(),
                path,
                if path == "dir" {
                    ActionOutputKind::Directory
                } else {
                    ActionOutputKind::File
                },
            )
        });
        let coords = [
            (2, 0),
            (1, 1),
            (1, 4),
            (1, 2),
            (1, 3),
            (1, 0),
            (1, 0),
            (1, 0),
        ];
        let expected = cargo_positions(2, 3, 1)
            .zip(coords)
            .map(|((at, kind), (action, output))| {
                (
                    at,
                    kind,
                    InputRef::Produced { action, output }.pack().unwrap(),
                )
            })
            .collect::<Vec<_>>();
        let mut inputs = expected.iter().map(|row| row.2).collect::<Vec<_>>();
        let script = expected[1..]
            .iter()
            .map(|&(at, kind, file)| (at - 2, kind, file))
            .collect::<Vec<_>>();
        let mut work = 2 * script.len();
        assert!(bind_local_cargo(&script, 4, &mut (work - 1)).is_err());
        bind_local_cargo(&script, 4, &mut work).unwrap();
        assert_eq!(work, 0);
        for (i, file) in [(0, expected[0].2), (2, script[1].2), (5, script[0].2)] {
            let mut changed = script.clone();
            changed[i].2 = file;
            assert!(bind_local_cargo(&changed, 4, &mut 14).is_err());
        }
        inputs.sort_unstable();
        inputs.dedup();
        let action = |name: &str, files: &[ActionOutput], inputs: Vec<PackedInputRef>| EdgeAction {
            owner: "@@//:build".into(),
            owner_id: 1,
            config_id: 1,
            role: ConfigurationRole::Target,
            family: name.into(),
            outputs: files
                .iter()
                .map(|o| OutputPath::Bin(o.root_relative_path().into()))
                .collect(),
            solib_portable_output: None,
            inputs: Some(inputs.into_boxed_slice()),
            source_inputs: Box::default(),
            source_symlink: None,
            repeated: 0,
        };
        let graph = |inputs| EdgeGraph {
            actions: vec![
                action("Rustc", &[], inputs),
                action("CargoBuildScriptRun", &outputs[..5], vec![]),
                action("ExtractCargoTomlEnvVars", &outputs[5..], vec![]),
                action("CargoBuildScriptRun", &outputs[..5], vec![]),
            ],
            source_paths: Vec::new(),
            source_visits: 0,
        };
        let full = graph(inputs.clone());
        let observed = || {
            cargo_positions(2, 3, 1)
                .zip(coords)
                .map(|((at, kind), (producer, slot))| {
                    (
                        at as u16,
                        kind,
                        ArtifactSlot {
                            producer,
                            output: &outputs[if producer == 2 { 5 } else { slot }],
                        },
                    )
                })
                .collect::<Vec<_>>()
        };
        let compare = |left: &EdgeGraph, right: &EdgeGraph, files| {
            let mut paired = Vec::new();
            let differences = pair_wrapper(
                (left, right, &[0, 1, 2, 3]),
                [0, 0],
                &expected,
                files,
                &[hash("left"); 24],
                &[hash("right"); 24],
                &mut paired,
            )?;
            Ok::<_, &'static str>((differences, paired.len()))
        };
        assert_eq!(compare(&full, &full, observed()), Ok((8, 8)));
        for i in 0..8 {
            let mut foreign = observed();
            foreign[i].2.producer = 3;
            assert!(compare(&full, &full, foreign).is_err());
            let mut missing = observed();
            missing.remove(i);
            assert!(compare(&full, &full, missing).is_err());
            let partial = graph(
                inputs
                    .iter()
                    .copied()
                    .filter(|v| *v != expected[i].2)
                    .collect(),
            );
            assert!(compare(&full, &partial, observed()).is_err());
            assert!(compare(&partial, &full, observed()).is_err());
        }
        let mut swapped = observed();
        swapped[2].2.output = &outputs[2];
        swapped[3].2.output = &outputs[4];
        assert!(compare(&full, &full, swapped).is_err());
        let mut reordered = observed();
        reordered.swap(6, 7);
        assert!(compare(&full, &full, reordered).is_err());
        let mut wrong = observed();
        wrong[7].1 = WrapperOperand::Tree(TreeRole::OutDir);
        assert!(compare(&full, &full, wrong).is_err());
    }

    #[test]
    fn bootstrap_pair_checks_both_exec_graphs_source_and_rustc_rosters() {
        let root = crate::runtime::configured_output::test_root();
        let outputs = [
            "lib.rlib",
            "tc/rust.sysroot",
            "tc/lib/std.rlib",
            BOOTSTRAP_OUTPUT,
            "tc/bin/rustc",
            "bin/libdep.rlib",
        ]
        .map(|path| ActionOutput::new(root.clone(), path, ActionOutputKind::File));
        let names = [
            "Rustc",
            "FileWrite",
            "Symlink",
            "ExecutableSymlink",
            "ExecutableSymlink",
            "Rustc",
        ];
        let graph = |link: bool, config_id| {
            let mut g = EdgeGraph {
                actions: outputs
                    .iter()
                    .enumerate()
                    .map(|(i, output)| EdgeAction {
                        owner: if i == 3 {
                            BOOTSTRAP_OWNER
                        } else {
                            "@@//:other"
                        }
                        .into(),
                        owner_id: 1,
                        config_id,
                        role: ConfigurationRole::Exec,
                        family: names[i].into(),
                        outputs: vec![OutputPath::Bin(output.root_relative_path().into())],
                        solib_portable_output: None,
                        inputs: Some(Box::default()),
                        source_inputs: Box::default(),
                        source_symlink: None,
                        repeated: 0,
                    })
                    .collect(),
                source_paths: vec![BOOTSTRAP_SOURCE.into()],
                source_visits: 1,
            };
            g.actions[0].inputs = Some((2..=4 + usize::from(link)).map(input).collect());
            g.actions[3].source_inputs = Box::new([0]);
            g
        };
        let file = |i| ArtifactSlot {
            producer: i,
            output: &outputs[i],
        };
        let compare = |left: &EdgeGraph, right: &EdgeGraph, link: bool, script: Option<usize>| {
            let mut totals = Totals::new(1);
            totals.work = 100_000;
            let mut bound = bootstrap_fixture(link, |_, _| {}).unwrap();
            bound.reserve(&mut totals.work).unwrap();
            let mut argv = vec![
                outputs[3].path(),
                "--",
                "slug/rustc",
                "root.rs",
                "--sysroot=slug",
                "-L",
                "slug/lib",
            ];
            if link {
                argv.extend(["--extern=dep=slug/bin/libdep.rlib", "-Ldependency=slug/bin"]);
            }
            let argv: Vec<_> = argv.into_iter().map(str::to_owned).collect();
            assert!(bound.admit(&mut totals.work, 100, 0));
            let paths = FamilyPaths {
                cli: None,
                bootstrap: script.map(file),
                primary_has_plus: false,
                unused_visits: [0; 4],
                link: link.then(|| FamilyLinks {
                    direct: vec![(7, "dep".into(), file(5))],
                    search: vec![(8, file(5))],
                }),
                donor: file(1),
                position: 4,
                operands: Vec::new(),
                stdlib: StdlibSearchObservation {
                    range: [5, 7],
                    members: vec![StdlibSearchMember {
                        group: 0,
                        file: file(2),
                    }],
                    digest: [1; 32],
                },
            };
            let result = totals.observe(
                (left, right, &[0, 1, 2, 3, 4, 5]),
                [0, 0],
                Ok(bound),
                Some(Ok(paths)),
                LogicalWords::summarize(&argv, true, false, |_, _| {})
                    .unwrap()
                    .1
                    .map(|words| (words, argv.as_slice())),
                &[RustcRole {
                    position: 2,
                    role: 1,
                    producer: 4,
                    slot: 0,
                }],
                true,
            );
            assert_eq!(totals.prior_wrapper_complete, 0);
            assert_eq!(totals.prior_complete, 0);
            assert_eq!(totals.complete, usize::from(result));
            result
        };
        for link in [false, true] {
            let good = graph(link, 1);
            let mut other = graph(link, 7);
            other.source_paths.insert(0, "other.sh".into());
            other.actions[3].source_inputs = Box::new([1]);
            assert!(compare(&good, &other, link, Some(3)));
            assert!(!compare(&good, &other, link, None));
            assert!(!compare(&good, &other, link, Some(4)));
            let reject = |bad: &EdgeGraph| {
                assert!(!compare(bad, &good, link, Some(3)));
                assert!(!compare(&good, bad, link, Some(3)));
            };
            reject(&graph(!link, 1));
            other.actions[3].source_inputs = Box::new([0]);
            reject(&other);
            let mut bad = graph(link, 1);
            bad.actions[3].inputs = Some(Box::new([input(5)]));
            reject(&bad);
            for i in [0, 3, 4] {
                let mut bad = graph(link, 1);
                bad.actions[i].config_id = 2;
                reject(&bad);
                bad.actions[i].config_id = 1;
                bad.actions[i].role = ConfigurationRole::Target;
                reject(&bad);
            }
            let mut bad = graph(link, 1);
            bad.actions[0].inputs = Some(
                (2..=4 + usize::from(link))
                    .filter(|&i| i != 3)
                    .map(input)
                    .collect(),
            );
            reject(&bad);
        }
    }

    #[test]
    fn ordered_pair_requires_the_exact_donor_members_env_and_all_other_words() {
        let root = crate::runtime::configured_output::test_root();
        let outputs = [
            "lib.rlib",
            "tc/rust.sysroot",
            "tc/lib/std.rlib",
            "env",
            "wrapper",
            "tc/bin/rustc",
            "bin/libdep.rlib",
        ]
        .map(|p| ActionOutput::new(root.clone(), p, ActionOutputKind::File));
        let names = [
            "Rustc",
            "FileWrite",
            "Symlink",
            "ExtractCargoTomlEnvVars",
            "Rustc",
            "ExecutableSymlink",
            "Rustc",
        ];
        let graph = EdgeGraph {
            actions: outputs
                .iter()
                .enumerate()
                .map(|(i, o)| EdgeAction {
                    owner: "@@//:toolchain".into(),
                    owner_id: 1,
                    config_id: 1,
                    role: ConfigurationRole::Target,
                    family: names[i].into(),
                    outputs: vec![OutputPath::Bin(o.root_relative_path().into())],
                    solib_portable_output: None,
                    inputs: Some(if i == 0 {
                        vec![input(2), input(3), input(4), input(5), input(6)].into_boxed_slice()
                    } else {
                        Box::default()
                    }),
                    source_inputs: Box::default(),
                    source_symlink: None,
                    repeated: 0,
                })
                .collect(),
            source_paths: Vec::new(),
            source_visits: 0,
        };
        // Count the wrapper once and reject missing, extra or unpaid inputs.
        let roster = |expected, mut work| dependency_roster(&graph, 0, expected, &mut work);
        assert_eq!(roster(BTreeSet::from([input(4), input(6)]), 5), Ok(()));
        assert_eq!(roster(BTreeSet::from([input(4), input(6)]), 4), Err(LIMIT));
        assert_eq!(roster(BTreeSet::from([input(4)]), 5), Err(ROLE));
        assert_eq!(
            roster(BTreeSet::from([input(4), input(6), input(7)]), 5),
            Err(ROLE)
        );
        let mut argv = WORDS.map(str::to_owned);
        for at in [0, 2, 4, 6, 8] {
            argv[at] = format!("slug/{}", argv[at]);
        }
        let observe = |argv: &[String],
                       anchor,
                       env,
                       stdlib,
                       equal,
                       primary_has_plus,
                       link: Option<(&str, usize, usize, &str)>| {
            let mut totals = Totals::new(1);
            totals.work = 100_000;
            let mut bound = bind("tc", "env").unwrap();
            if let Some((name, _, _, _)) = link {
                bound.link = Some(Links {
                    direct: vec![(9, input(6), name.to_owned())],
                    search: vec![(10, input(6))],
                });
                bound.words.hashes[9] = hash(&format!("--extern={name}=bin/libdep.rlib"));
                bound.words.hashes[10] = hash("-Ldependency=bin");
            }
            bound.reserve(&mut totals.work).unwrap();
            let file = |i: usize| ArtifactSlot {
                producer: i,
                output: &outputs[i],
            };
            let paths = FamilyPaths {
                cli: None,
                bootstrap: None,
                primary_has_plus,
                unused_visits: [500, 1200, 0, 0],
                link: link.map(|(_, pos, producer, alias)| FamilyLinks {
                    direct: vec![(pos, alias.to_owned(), file(producer))],
                    search: vec![(pos + 1, file(producer))],
                }),
                donor: file(anchor),
                position: 6,
                operands: vec![(2, WrapperOperand::Env, file(env))],
                stdlib: StdlibSearchObservation {
                    range: [7, 9],
                    members: vec![StdlibSearchMember {
                        group: 0,
                        file: file(stdlib),
                    }],
                    digest: [1; 32],
                },
            };
            let roles = [
                RustcRole {
                    position: 0,
                    role: 0,
                    producer: 4,
                    slot: 0,
                },
                RustcRole {
                    position: 4,
                    role: 1,
                    producer: 5,
                    slot: 0,
                },
            ];
            assert_eq!(bound.lookup_spare(&graph, &graph, &paths), 0);
            let scan = super::super::rustc_family_word_quote(argv, &mut 100_000).unwrap();
            let mut short = GENERATED_LOOKUPS + 4 + 3 * scan + bound.words.hashes.len() - 1;
            assert!(!bound.admit(&mut short, scan, 0));
            assert_eq!(bound.lookup_spare(&graph, &graph, &paths), 0);
            assert!(bound.admit(&mut totals.work, scan, 0));
            assert!(!bound.admit(&mut totals.work, scan, 0));
            if link.is_some() {
                assert_eq!(bound.lookup_spare(&graph, &graph, &paths), 0);
            } else {
                let blocks = outputs[anchor].path().len().div_ceil(64)
                    + outputs[env].path().len().div_ceil(64);
                assert_eq!(
                    bound.lookup_spare(&graph, &graph, &paths),
                    256 - 32 - 4 * blocks - 40
                );
            }
            let complete = totals.observe(
                (&graph, &graph, &[0, 1, 2, 3, 4, 5, 6]),
                [0, 0],
                Ok(bound),
                Some(Ok(paths)),
                LogicalWords::summarize(argv, true, false, |_, _| {})
                    .unwrap()
                    .1
                    .map(|words| (words, argv)),
                &roles,
                equal,
            );
            (complete, totals.finish())
        };
        let compare = |argv: &[String], anchor, env, stdlib, equal, plus| {
            observe(argv, anchor, env, stdlib, equal, plus, None)
        };
        let linked = |name: &str, at, producer, alias: &str| {
            let mut args = argv.clone();
            args[9] = format!("--extern={alias}=slug/bin/libdep.rlib");
            args[10] = "-Ldependency=slug/bin".into();
            observe(
                &args,
                1,
                3,
                2,
                true,
                true,
                Some((name, at, producer, alias)),
            )
        };
        let (complete, first) = linked("alias", 9, 6, "alias");
        assert!(complete);
        assert_eq!(first["word_counts"], json!([4, 7, 0]));
        assert_eq!(first["single_externs"], 1);
        assert_eq!(first["prior_wrapper_complete"], 0);
        let (complete, renamed) = linked("renamed", 9, 6, "renamed");
        assert!(complete);
        assert_ne!(first["complete_sha256"], renamed["complete_sha256"]);
        assert!(!linked("alias", 9, 6, "other").0);
        assert!(!linked("alias", 9, 4, "alias").0);
        assert!(!linked("alias", 8, 6, "alias").0);
        let (complete, report) = compare(&argv, 1, 3, 2, true, false);
        assert!(complete);
        assert_eq!(report["word_counts"], json!([6, 5, 0]));
        assert_eq!(report["complete"], 1);
        let frame = hex::decode(report["complete_frames"].as_str().unwrap()).unwrap();
        assert_eq!(frame.len(), FRAME_BYTES);
        assert_eq!(&frame[..4], &50u32.to_be_bytes());
        assert_eq!(&frame[4..8], &[0; 4]);
        let mut replay = Sha256::new();
        replay.update(b"slug.stage103.ordered-rustc-family\0v1");
        replay.update([0; 8]);
        replay.update(11u32.to_be_bytes());
        replay.update(&frame[8..]);
        assert_eq!(report["complete_sha256"], hex::encode(replay.finalize()));
        assert_eq!(report["prior_alphabet_complete"], 1);
        assert_eq!(report["prior_alphabet_sha256"], report["complete_sha256"]);
        let (complete, external) = compare(&argv, 1, 3, 2, true, true);
        assert!(complete);
        assert_eq!(external["plus_primaries"], 1);
        assert_eq!(external["complete_sha256"], report["complete_sha256"]);
        assert_eq!(external["prior_alphabet_complete"], 0);
        assert!(external["prior_alphabet_sha256"].is_null());
        for (anchor, env, stdlib, equal) in [
            (2, 3, 2, true),
            (1, 2, 2, true),
            (1, 3, 3, true),
            (1, 3, 2, false),
        ] {
            let (complete, report) = compare(&argv, anchor, env, stdlib, equal, false);
            assert!(!complete);
            assert_eq!(report["refused"], 1);
        }
        assert!(!compare(&argv[..10], 1, 3, 2, true, false).0);
        argv.swap(9, 10);
        let (complete, report) = compare(&argv, 1, 3, 2, true, false);
        assert!(!complete);
        assert_eq!(report["word_counts"], json!([4, 5, 2]));
        assert_eq!(report["first_open"]["sample"][0][2], "literal");
        argv[9] = "--extern=name=dir/libother.rlib".to_owned();
        let (complete, report) = compare(&argv, 1, 3, 2, true, false);
        assert!(!complete);
        assert_eq!(report["first_open"]["sample"][0][2], "extern");
        assert!(report["complete_sha256"].is_null());
        assert_eq!(report["complete_frames"], "");
    }
}
