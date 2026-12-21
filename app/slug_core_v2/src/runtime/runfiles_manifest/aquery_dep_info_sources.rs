//! Compact, configured source evidence for the pinned transitive CrateInfo cohort.
//!
//! The Bazel formatter admits only ordinary sources in the output owner's
//! external root package. A relative target name then determines both the
//! typed Source label and its exec path. The latter is checked separately
//! on each paired Rustc producer before the edge graphs are released.

use std::path::Path;

use serde_json::Value;
use serde_json::json;
use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::AnalysisDepsetSuccessor;
use slug_build_api_v2::AnalysisValue;
use slug_build_api_v2::AnalysisValueKind;
use slug_build_api_v2::AnalysisValueType;
use slug_build_api_v2::DepsetOrder;
use slug_build_api_v2::ProviderOccurrence;

use super::super::crate_info::FIELDS;
use super::DIRECT_VARIANT_OWNER;
use super::Field;
use super::File;
use super::FileSlot;
use super::MAX_COORDINATE;
use super::MAX_MEMBERS;
use super::MAX_WIRE;
use super::PairedAquery;
use super::SelectedRows;
use super::Verdict;
use super::files;
use super::fixture;
use super::items;
use super::relative;
use super::text;

const FORMATTER: &str = "70a748b0cecaa843bd0e87dc5019ab5f2083450135cd4b053aa907a49c19c61d";
const MAX_BYTES: usize = 256 << 10;
type Positions = [u16; MAX_MEMBERS];

pub(super) struct Capture<'a> {
    sha: &'a str,
    rows: Value,
}

struct Row<'a> {
    repo: &'a str,
    edition: &'a str,
    root: usize,
    names: &'a [Value],
}

pub(super) struct Paired<'a> {
    sha: &'a str,
    rows: Vec<Row<'a>>,
    files: usize,
    inputs: [usize; 2],
    body: [usize; 3],
}

fn debit(work: &mut usize, count: usize) -> Result<(), &'static str> {
    *work = work.checked_sub(count).ok_or("crate_source_work")?;
    Ok(())
}

impl<'a> Capture<'a> {
    pub(super) fn read(entry: &'a Value, graph: &Path, dep_bytes: usize) -> Self {
        assert_eq!(entry.as_object().unwrap().len(), 4);
        assert_eq!(entry["scope"], "slug-dep-info-crate-sources-v1");
        assert_eq!(entry["formatter_sha256"], FORMATTER);
        let path = Path::new(text(&entry["path"]).unwrap());
        assert_eq!(path, graph.with_file_name("bazel-crate-sources.json"));
        let sha = text(&entry["sha256"]).unwrap();
        super::checksum(sha).unwrap();
        let limit = MAX_BYTES.min(MAX_WIRE.checked_sub(dep_bytes).unwrap());
        let raw = fixture::read_pinned(entry, "path", "sha256", limit as u64);
        let line = raw.strip_suffix(b"\n").expect("crate sources final LF");
        assert!(line.is_ascii() && !line.contains(&b'\n') && !line.contains(&b'\r'));
        Self {
            sha,
            rows: serde_json::from_slice(line).expect("crate sources JSON"),
        }
    }

    pub(super) fn pair<'r>(
        &'r self,
        selected: &'r SelectedRows<'r>,
        graph: &PairedAquery<'_>,
        work: &mut usize,
        scratch: &mut usize,
    ) -> Result<Paired<'r>, &'static str> {
        let fields = selected.0[DIRECT_VARIANT_OWNER]
            .as_ref()
            .ok_or("crate_source_schema")?;
        let Field::CrateMembers(crates) = &fields[5] else {
            return Err("crate_source_members");
        };
        let outputs = files(&fields[4]);
        let records = items(&self.rows)?;
        if records.len() != crates.len() || records.len() != outputs.len() || records.is_empty() {
            return Err("crate_source_count");
        }
        // One reusable sort index, no copies of source strings or new File proofs.
        let bytes = size_of::<Positions>() + records.len() * size_of::<Row<'_>>();
        *scratch = scratch.checked_sub(bytes).ok_or("crate_source_storage")?;
        debit(work, MAX_MEMBERS + records.len())?;
        let mut positions = [0u16; MAX_MEMBERS];
        let mut rows = Vec::with_capacity(records.len());
        let mut inputs = [0; 2];
        let mut left = MAX_MEMBERS;
        for (record, output) in records.iter().zip(outputs) {
            let row = Row::parse(record, output, &mut left)?;
            let order = row.positions(&mut positions, work)?;
            let Some(FileSlot::Unique(slot)) = graph.bazel_files.paths.get(output.path) else {
                return Err("crate_source_output");
            };
            let peer = *graph
                .counterparts
                .get(slot.action)
                .ok_or("crate_source_peer")?;
            for (lane, (edges, action)) in [(graph.bazel, slot.action), (graph.slug, peer)]
                .into_iter()
                .enumerate()
            {
                let action = edges.actions.get(action).ok_or("crate_source_action")?;
                if slot.directory
                    || action.family != "Rustc"
                    || action.owner != output.owner
                    || action.outputs.get(slot.slot).is_none()
                    || action.inputs.is_none()
                {
                    return Err("crate_source_producer");
                }
                inputs[lane] +=
                    row.matches(order, &edges.source_paths, &action.source_inputs, work)?;
            }
            rows.push(row);
        }
        Ok(Paired {
            sha: self.sha,
            rows,
            files: MAX_MEMBERS - left,
            inputs,
            body: [0, 0, records.len()],
        })
    }
}

impl<'a> Row<'a> {
    fn parse(record: &'a Value, output: &File<'a>, left: &mut usize) -> Result<Self, &'static str> {
        let [path, edition, root, names] = items(record)? else {
            return Err("crate_source_width");
        };
        let repo = output
            .owner
            .strip_prefix("@@")
            .and_then(|s| s.split_once("//:"))
            .map(|(repo, _)| repo)
            .filter(|repo| !repo.contains('/') && relative(repo, false))
            .ok_or("crate_source_repo")?;
        let names = items(names)?;
        let edition = text(edition)?;
        let root = root
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or("crate_source_root")?;
        if path != output.path
            || !matches!(edition, "2015" | "2018" | "2021" | "2024")
            || root >= names.len()
        {
            return Err("crate_source_binding");
        }
        *left = left.checked_sub(names.len()).ok_or("crate_source_limit")?;
        for value in names {
            let name = text(value)?;
            if !relative(name, false)
                || "external//".len() + repo.len() + name.len() > MAX_COORDINATE
            {
                return Err("crate_source_name");
            }
        }
        Ok(Self {
            repo,
            edition,
            root,
            names,
        })
    }

    fn name(&self, index: usize) -> &str {
        self.names[index].as_str().expect("validated target name")
    }

    fn positions<'b>(
        &self,
        positions: &'b mut Positions,
        work: &mut usize,
    ) -> Result<&'b [u16], &'static str> {
        let indices = &mut positions[..self.names.len()];
        debit(work, indices.len() * 2)?;
        for (i, slot) in indices.iter_mut().enumerate() {
            *slot = i as u16;
        }
        let mut comparisons = 0;
        indices.sort_unstable_by(|&a, &b| {
            comparisons += 1;
            self.name(a as usize).cmp(self.name(b as usize))
        });
        debit(work, comparisons)?;
        if indices
            .windows(2)
            .any(|w| self.name(w[0] as usize) == self.name(w[1] as usize))
        {
            return Err("crate_source_duplicate");
        }
        Ok(indices)
    }

    fn matches(
        &self,
        order: &[u16],
        paths: &[String],
        ids: &[u32],
        work: &mut usize,
    ) -> Result<usize, &'static str> {
        // Both graphs already reject path collisions and duplicate source IDs.
        // IDs are graph-local. Only this producer's declared inputs count.
        debit(work, ids.len())?;
        let mut count = 0;
        for &id in ids {
            let path = paths.get(id as usize).ok_or("crate_source_id")?;
            let Some((repo, target)) = path
                .strip_prefix("external/")
                .and_then(|s| s.split_once('/'))
            else {
                continue;
            };
            if repo == self.repo {
                debit(work, 2 + order.len().ilog2() as usize)?;
                count += usize::from(
                    order
                        .binary_search_by(|&i| self.name(i as usize).cmp(target))
                        .is_ok(),
                );
            }
        }
        Ok(count)
    }

    fn source(&self, value: &AnalysisValue, index: usize) -> bool {
        matches!(value.kind(), AnalysisValueKind::Artifact(AnalysisArtifact::Source(label))
            if label.mapping_id().is_none() && label.package().repo().as_str() == self.repo
                && label.package().package().as_str().is_empty() && label.target().as_str() == self.name(index))
    }

    fn compare(&self, info: &ProviderOccurrence, work: &mut usize) -> Verdict {
        if debit(work, FIELDS.len() + 14 + self.names.len()).is_err() {
            return Verdict::Open;
        }
        // The formatter proved the same schema, including the one absent
        // field. An absent value never substitutes for an explicit None.
        let field = |name: &str| info.field(name).map(AnalysisValue::kind);
        if info.fields().len() != FIELDS.len() - 1
            || !FIELDS.iter().all(|&name| info.field(name).is_some() == (name != "std_dylib"))
            || !["metadata", "rustc_output", "rustc_rmeta_output", "wrapped_crate_type"].iter()
                .all(|name| matches!(field(name), Some(AnalysisValueKind::None)))
            || !["is_test", "metadata_supports_pipelining"].iter()
                .all(|name| matches!(field(name), Some(AnalysisValueKind::Boolean(false))))
            || !["extra_named_deps", "data"].iter().all(|name|
                matches!(field(name), Some(AnalysisValueKind::Depset(ds)) if ds.is_empty() && ds.order() == DepsetOrder::Default))
            || !matches!(field("cfgs"), Some(AnalysisValueKind::List([])))
            || !matches!(field("root_path"), Some(AnalysisValueKind::String("")))
            || !matches!(field("edition"), Some(AnalysisValueKind::String(edition)) if edition == self.edition)
            || !info.field("root").is_some_and(|value| self.source(value, self.root))
        {
            return Verdict::Different;
        }
        let Some(AnalysisValueKind::Depset(srcs)) = field("srcs") else {
            return Verdict::Different;
        };
        if srcs.order() != DepsetOrder::Default
            || srcs.element_type() != AnalysisValueType::Artifact
        {
            return Verdict::Different;
        }
        // Default order on a direct-only row is first encounter order.
        // Exact positional equality to distinct targets also proves uniqueness.
        let slots = srcs.successors();
        if slots.len() != self.names.len() {
            return Verdict::Open;
        }
        let mut verdict = Verdict::Matched;
        for (i, member) in slots.enumerate() {
            let AnalysisDepsetSuccessor::Direct(value) = member else {
                return Verdict::Open;
            };
            if !self.source(value, i) {
                verdict = Verdict::Different;
            }
        }
        verdict
    }
}

impl Paired<'_> {
    // Called only after every member matched the nominal v5 projection,
    // including the exact generated output and its paired producer slot.
    pub(super) fn compare(&mut self, members: &[AnalysisValue], work: &mut usize) {
        if self.inputs != [self.files; 2] || self.rows.len() != members.len() {
            return;
        }
        self.body = [0; 3];
        for (row, member) in self.rows.iter().zip(members) {
            let verdict = match member.kind() {
                AnalysisValueKind::Provider(info) => row.compare(info, work),
                _ => Verdict::Open,
            };
            self.body[verdict as usize] += 1;
        }
    }

    pub(super) fn report(&self) -> Value {
        json!({"sha256":self.sha, "crates":self.rows.len(), "files":self.files,
               "inputs":self.inputs, "body":self.body})
    }
}

#[cfg(test)]
mod tests {
    use slug_build_api_v2::AnalysisDepset;
    use slug_build_api_v2::ProviderId;
    use slug_build_api_v2::ProviderIdentity;
    use slug_identity_v2::CanonicalLabel;

    use super::*;

    fn output() -> File<'static> {
        File {
            owner: "@@dep//:library",
            root: "bazel-out/cfg/bin",
            path: "bazel-out/cfg/bin/external/dep/lib.rlib",
            source: false,
            directory: false,
            symlink: false,
        }
    }

    #[test]
    fn source_rows_bind_exact_output_unique_names_and_limits() {
        let output = output();
        let valid = json!([output.path, "2021", 1, ["z.rs", "src/lib.rs"]]);
        let check = |record: &Value, mut left, mut work| {
            let row = Row::parse(record, &output, &mut left)?;
            row.positions(&mut [0; MAX_MEMBERS], &mut work)?;
            Ok::<_, &'static str>((left, work))
        };
        let (left, work) = check(&valid, 2, 100).unwrap();
        assert_eq!(left, 0);
        assert!(check(&valid, 1, 100).is_err());
        assert!(check(&valid, 2, 100 - work - 1).is_err());
        for (i, value) in [
            (0, json!("bazel-out/other/bin/external/dep/lib.rlib")),
            (1, json!("next")),
            (2, json!(true)),
            (2, json!(2)),
            (3, json!(["a", "a"])),
            (3, json!(["p/../a", "b"])),
            (3, json!(["x".repeat(MAX_COORDINATE), "b"])),
        ] {
            let mut changed = valid.clone();
            changed[i] = value;
            assert!(check(&changed, 2, 100).is_err());
        }
    }

    #[test]
    fn producer_source_ids_are_graph_local_and_scoped_to_one_action() {
        let record = json!([output().path, "2021", 1, ["z.rs", "src/lib.rs"]]);
        let row = Row::parse(&record, &output(), &mut 2).unwrap();
        let mut storage = [0; MAX_MEMBERS];
        let order = row.positions(&mut storage, &mut 100).unwrap();
        assert_eq!(order, [1, 0]);
        let mut paths = [
            "external/dep/src/lib.rs",
            "external/dependency/z.rs",
            "external/dep/z.rs",
        ]
        .map(str::to_owned);
        assert_eq!(row.matches(order, &paths, &[0, 1], &mut 100), Ok(1));
        assert_eq!(row.matches(order, &paths, &[0, 2], &mut 100), Ok(2));
        paths.swap(0, 1);
        assert_eq!(row.matches(order, &paths, &[0, 2], &mut 100), Ok(1));
        assert_eq!(row.matches(order, &paths, &[1, 2], &mut 100), Ok(2));
        assert!(row.matches(order, &paths, &[1, 2], &mut 1).is_err());
        assert!(row.matches(order, &paths, &[3], &mut 100).is_err());
    }

    #[test]
    fn ordered_sources_require_typed_external_owners_roots_and_schema() {
        let record = json!([output().path, "2021", 1, ["z.rs", "src/lib.rs"]]);
        let row = Row::parse(&record, &output(), &mut 2).unwrap();
        let source = |label| {
            AnalysisValue::artifact(AnalysisArtifact::Source(
                CanonicalLabel::parse(label).unwrap(),
            ))
        };
        let first = source("@@dep//:z.rs");
        let root = source("@@dep//:src/lib.rs");
        let shadow = source("@@//external/dep:src/lib.rs");
        let ds = |order, a: &AnalysisValue, b: &AnalysisValue| {
            AnalysisValue::depset(
                AnalysisDepset::new(order, vec![a.clone(), b.clone()], vec![]).unwrap(),
            )
        };
        let empty = AnalysisValue::depset(AnalysisDepset::empty(DepsetOrder::Default));
        let valid = ds(DepsetOrder::Default, &first, &root);
        let check = |changed: &str, replacement: AnalysisValue, absent: &str, mut work| {
            let provider = ProviderOccurrence::new(
                ProviderIdentity::user(
                    ProviderId::new(super::super::PROVIDER_SOURCE, "CrateInfo").unwrap(),
                ),
                FIELDS
                    .into_iter()
                    .filter(|name| *name != absent)
                    .map(|name| {
                        let value = match name {
                            n if n == changed => replacement.clone(),
                            "cfgs" => AnalysisValue::list(Vec::new()),
                            "data" | "extra_named_deps" => empty.clone(),
                            "is_test" | "metadata_supports_pipelining" => {
                                AnalysisValue::boolean(false)
                            }
                            "root_path" => AnalysisValue::string(""),
                            "edition" => AnalysisValue::string("2021"),
                            "root" => root.clone(),
                            "srcs" => valid.clone(),
                            _ => AnalysisValue::none(),
                        };
                        (name, value)
                    }),
            )
            .with_schema_classification(true);
            row.compare(&provider, &mut work)
        };
        assert_eq!(
            check("", AnalysisValue::none(), "std_dylib", 100),
            Verdict::Matched
        );
        assert_eq!(
            check("", AnalysisValue::none(), "metadata", 100),
            Verdict::Different
        );
        assert_eq!(
            check("", AnalysisValue::none(), "std_dylib", 0),
            Verdict::Open
        );
        for (key, value) in [
            ("edition", AnalysisValue::string("2018")),
            ("root_path", AnalysisValue::string("src")),
            ("metadata", root.clone()),
            ("is_test", AnalysisValue::boolean(true)),
            ("data", valid.clone()),
            ("root", first.clone()),
            ("root", shadow.clone()),
            ("srcs", ds(DepsetOrder::Default, &first, &shadow)),
            ("srcs", ds(DepsetOrder::Default, &root, &first)),
            ("srcs", ds(DepsetOrder::Postorder, &first, &root)),
        ] {
            assert_eq!(
                check(key, value, "std_dylib", 100),
                Verdict::Different,
                "{key}"
            );
        }
        let inner = AnalysisDepset::new(
            DepsetOrder::Default,
            vec![first.clone(), root.clone()],
            vec![],
        )
        .unwrap();
        // A direct mismatch cannot settle a row with a later transitive slot.
        use slug_build_api_v2::AnalysisDepsetInput;
        use slug_build_api_v2::AnalysisDepsetOccurrence;
        let nested = AnalysisValue::depset(
            AnalysisDepset::from_canonical_successors(
                AnalysisDepsetOccurrence::new(),
                DepsetOrder::Default,
                2,
                vec![
                    AnalysisDepsetInput::Direct(root.clone()),
                    AnalysisDepsetInput::Transitive(inner),
                ],
            )
            .unwrap(),
        );
        assert_eq!(check("srcs", nested, "std_dylib", 100), Verdict::Open);
    }
}
