//! Ordered argument evidence for wrapped Rustc actions on the paired graph.
//! Raw words match by position. Only roles authenticated on both sides may
//! replace a word, and the original literal and role checks remain mandatory.

use std::collections::BTreeMap;

use serde_json::Value;
use serde_json::json;
use sha2::Digest;
use sha2::Sha256;

use super::super::edges::EdgeGraph;
use super::super::edges::InputRef;
use super::super::edges::PackedInputRef;
use super::super::rustc_wrapper_pair::WordIdentity;
use super::super::rustc_wrapper_pair::WordRole;
use super::super::rustc_wrapper_pair::{self as pair};
use super::RUSTC_ROLE_NAMES;
use super::RustcRawRow;
use super::RustcRole;
use super::debit_role_quote;
use super::rustc_sha;
use crate::runtime::aquery_receipt::RUSTC_FILE_ROLE_VISITS;
use crate::runtime::aquery_receipt::rustc_wrapper::FamilyPaths;
use crate::runtime::aquery_receipt::rustc_wrapper::FamilyRequest;
use crate::runtime::aquery_receipt::rustc_wrapper::LogicalWords;

const INVALID: &str = "rustc_family_ordered_capture";
const LIMIT: &str = "rustc_family_ordered_work";
const ROLE: &str = "rustc_family_ordered_role";

type Hash = [u8; 32];
type Wire = (u32, String, (usize, u32), Option<(usize, u32)>);

pub(in super::super) struct Request {
    pub(in super::super) compiler: u32,
    pub(in super::super) marker: u32,
    pub(in super::super) env: Option<(usize, u32)>,
    source: usize,
    position: usize,
    words: LogicalWords,
}

pub(in super::super) struct Bound {
    words: LogicalWords,
    position: usize,
    donor: PackedInputRef,
    env: Option<(usize, PackedInputRef)>,
    stdlib: pair::BoundStdlibSearch,
    reserved: bool,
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
    for (primary, packed, (position, marker), env) in rows {
        let row = raw.get(&primary).ok_or(INVALID)?;
        let (count, digest, _, _, opened) = &row.6;
        if primary <= previous
            || row.1 != "Rustc"
            || marker == 0
            || opened[..2] != [0, 0]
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
        if *launch < 2
            || launch % 2 != 0
            || source >= position
            || position >= *count
            || hashes[launch - 1] != hash("--")
            || row.7.first().is_none_or(|r| r.1 != "wrapper")
        {
            return Err(INVALID);
        }
        if let Some((at, id)) = env {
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
        }
        for (at, _, _, digest) in &row.7 {
            if *at == source
                || *at == position
                || env.is_some_and(|e| e.0 == *at)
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
                compiler: *compiler,
                marker,
                position,
                source,
                words,
                env,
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
        env: Option<(usize, PackedInputRef, Hash)>,
        work: &mut usize,
        visit: impl FnOnce(
            &mut usize,
            &mut dyn FnMut(PackedInputRef, Hash, &mut usize) -> Result<(), &'static str>,
        ) -> Result<(), &'static str>,
    ) -> Result<Bound, &'static str> {
        if self.words.hashes[self.position] != hash(&format!("--sysroot={root}"))
            || self.env.map(|e| e.0) != env.map(|e| e.0)
            || env.is_some_and(|(position, _, digest)| self.words.hashes[position] != digest)
        {
            return Err(INVALID);
        }
        let stdlib = window(work, |budget| {
            pair::bind_stdlib_search_words_metered(budget, &self.words, self.source, visit)
        })?;
        Ok(Bound {
            words: self.words,
            position: self.position,
            donor,
            env: env.map(|(p, input, _)| (p, input)),
            stdlib,
            reserved: false,
        })
    }
}

impl Bound {
    pub(super) fn reserve(&mut self, work: &mut usize) -> Option<FamilyRequest> {
        let request = FamilyRequest {
            env_file: self.env.is_some(),
        };
        if self.reserved || !debit_role_quote(work, request.quote()) {
            return None;
        }
        self.reserved = true;
        Some(request)
    }

    /// Pay the selected action's additional word hashes, ordered comparison,
    /// bounded scalar registration scan, and generated File lookups.
    pub(super) fn admit(&self, work: &mut usize, scan: usize, retained: usize) -> bool {
        self.reserved && debit_role_quote(work, 256 + retained + 6 * scan + self.words.hashes.len())
    }
}

pub(super) struct Totals {
    requested: usize,
    compared: usize,
    complete: usize,
    env_files: usize,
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
            compared: 0,
            complete: 0,
            env_files: 0,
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
        argv: &[String],
        roles: &[RustcRole],
        roles_equal: bool,
    ) -> bool {
        let result = (|| {
            let bound = expected?;
            let paths = paths.ok_or("rustc_family_ordered_unavailable")??;
            if !roles_equal || !bound.reserved || bound.position != paths.position {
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
            let actual = LogicalWords::capture(argv, Vec::new())?;
            let mut paired = Vec::new();
            paired
                .try_reserve_exact(roles.len() + 2 + groups)
                .map_err(|_| LIMIT)?;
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
            match (bound.env, paths.env) {
                (Some((at, input)), Some((position, file))) if at == usize::from(position) => {
                    let translated = pair::pair_output(bazel, slug, counterparts, input, &file)?;
                    if !pair::has_input(bazel, left, input)
                        || !pair::has_input(slug, right, translated)
                    {
                        return Err(ROLE);
                    }
                    paired.push(WordRole {
                        position: at,
                        identity: pair::logical_artifact(input)?,
                        affix: "--env-file",
                    });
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
            let comparison = pair::compare_ordered_words(&bound.words, &actual, &paired, &paired)?;
            self.compared += 1;
            self.plus_primaries += usize::from(paths.primary_has_plus);
            self.members += paths.stdlib.members.len();
            self.env_files += usize::from(bound.env.is_some());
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
            self.complete += 1;
            let commit = |digest: &mut Sha256| {
                for value in [left, right, actual.hashes.len()] {
                    digest.update((value as u32).to_be_bytes());
                }
                digest.update(comparison.digest);
            };
            commit(&mut self.digest);
            // Replay the prior primary alphabet on these exact successful
            // comparisons, preserving the original order and digest domain.
            if !paths.primary_has_plus {
                self.prior_complete += 1;
                commit(&mut self.prior_digest);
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
            "prior_alphabet_complete":self.prior_complete,
            "prior_alphabet_sha256":(self.prior_complete>0).then(||hex::encode(self.prior_digest.finalize())),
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
    use crate::runtime::aquery_receipt::rustc_wrapper::ArtifactSlot;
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
        let packed = WORDS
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
                (WORDS.len(), digest, 1, hex::encode(hash("--")), [0, 0, 8]),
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

    fn bind(root: &str, env: &str) -> Result<Bound, &'static str> {
        let mut work = 20_000;
        request(|_| {})?.bind(
            input(1),
            root,
            Some((2, input(3), hash(env))),
            &mut work,
            |work, record| record(input(2), hash(WORDS[8]), work),
        )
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
        let quote = FamilyRequest { env_file: true }.quote();
        let mut work = quote - 1;
        assert!(bound.reserve(&mut work).is_none());
        assert_eq!(work, quote - 1);
        work += 1;
        assert!(bound.reserve(&mut work).unwrap().env_file);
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
    fn ordered_pair_requires_the_exact_donor_members_env_and_all_other_words() {
        let root = crate::runtime::configured_output::test_root();
        let outputs = [
            "lib.rlib",
            "tc/rust.sysroot",
            "tc/lib/std.rlib",
            "env",
            "wrapper",
            "tc/bin/rustc",
        ]
        .map(|p| ActionOutput::new(root.clone(), p, ActionOutputKind::File));
        let names = [
            "Rustc",
            "FileWrite",
            "Symlink",
            "ExtractCargoTomlEnvVars",
            "Rustc",
            "ExecutableSymlink",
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
                        vec![input(2), input(3), input(4), input(5)].into_boxed_slice()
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
        let mut argv = WORDS.map(str::to_owned);
        for at in [0, 2, 4, 6, 8] {
            argv[at] = format!("slug/{}", argv[at]);
        }
        let compare = |argv: &[String], anchor, env, stdlib, equal, primary_has_plus| {
            let mut totals = Totals::new(1);
            totals.work = 100_000;
            let mut bound = bind("tc", "env").unwrap();
            bound.reserve(&mut totals.work).unwrap();
            let file = |i: usize| ArtifactSlot {
                producer: i,
                output: &outputs[i],
            };
            let paths = FamilyPaths {
                primary_has_plus,
                donor: file(anchor),
                position: 6,
                env: Some((2, file(env))),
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
            let complete = totals.observe(
                (&graph, &graph, &[0, 1, 2, 3, 4, 5]),
                [0, 0],
                Ok(bound),
                Some(Ok(paths)),
                argv,
                &roles,
                equal,
            );
            (complete, totals.finish())
        };
        let (complete, report) = compare(&argv, 1, 3, 2, true, false);
        assert!(complete);
        assert_eq!(report["word_counts"], json!([6, 5, 0]));
        assert_eq!(report["complete"], 1);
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
        assert!(report["complete_sha256"].is_null());
    }
}
