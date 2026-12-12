//! Retained C++ value roots, using the compiler recipe's owned publication.
//! Definition ordinals preserve aliases across the roots and actions. Native
//! guards stay local to the receipt and their addresses never enter its bytes.

use std::mem::size_of;

use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::AnalysisDepset;
use slug_build_api_v2::AnalysisDepsetNodeIdentity;
use slug_build_api_v2::AnalysisDepsetOccurrence;
use slug_build_api_v2::AnalysisDepsetSuccessor;
use slug_build_api_v2::AnalysisNumber;
use slug_build_api_v2::AnalysisValue;
use slug_build_api_v2::AnalysisValueKind;
use slug_build_api_v2::ArtifactInputSource;
use slug_build_api_v2::ArtifactInputs;
use slug_build_api_v2::CcHeaderInfo;
use slug_build_api_v2::CcHeaderInfoOccurrence;
use slug_build_api_v2::DepsetOrder;
use slug_build_api_v2::ProviderIdentity;
use slug_build_api_v2::analysis_value::AnalysisProjectionIdentity;
use slug_build_api_v2::cc_variables::CcToolchainVariables;
use slug_build_api_v2::cc_variables::CcVariableCacheEntry;
use slug_build_api_v2::cc_variables::CcVariablesKind;
use slug_build_api_v2::cc_variables::CcVariablesOccurrence;
use slug_build_api_v2::published_value::PublishedNode;
use slug_build_api_v2::published_value::PublishedValueIdentity;
use slug_build_api_v2::published_value::PublishedValueRef;
use slug_query_v2::receipt::GraphReceiptError;
use slug_query_v2::receipt::GraphReceiptLimit;
use slug_query_v2::receipt::GraphReceiptValue;
use slug_query_v2::receipt::WrittenGraphValue;
use starlark_map::small_map::SmallMap;

use super::super::aquery_file_action_fields::write_field_artifact;
use super::super::configured_receipt::write_label;
use super::super::configured_receipt::write_provider_identity;

const MAX_NODES: usize = 4096;
const MAX_SCRATCH: usize = 1 << 20;
type Written = Result<WrittenGraphValue, GraphReceiptError>;

fn same_variable_body(left: &CcToolchainVariables, right: &CcToolchainVariables) -> bool {
    let (left, right) = (left.model(), right.model());
    // Analysis can lower the shared EmptyVariablesHolder occurrence into
    // independent bodies. An empty body has no descendant aliases to compare.
    std::ptr::eq(left, right)
        || (left.kind == right.kind
            && [left, right].into_iter().all(|body| {
                body.parent.is_none() && body.locals.is_empty() && body.cache.is_empty()
            }))
}

#[derive(Eq, Hash, PartialEq)]
enum Key {
    Variable(CcVariablesOccurrence),
    Container(AnalysisProjectionIdentity),
    Depset(AnalysisDepsetNodeIdentity),
    Header(CcHeaderInfoOccurrence),
    Original(PublishedValueIdentity),
}

#[derive(Clone)]
enum Node {
    Variable(CcToolchainVariables),
    Container(AnalysisValue),
    Depset(AnalysisDepset),
    Header(CcHeaderInfo),
    Original(PublishedValueRef),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum CppOmissionSite {
    Original(&'static str),
    Native(&'static str),
    FilesToRun {
        role: &'static str,
        launch: &'static str,
    },
}

impl std::fmt::Display for CppOmissionSite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Original(kind) => {
                write!(f, "cpp_original_{}", kind.to_ascii_lowercase())
            }
            Self::Native(kind) => write!(f, "cpp_native_{}", kind.to_ascii_lowercase()),
            Self::FilesToRun { role, launch } => write!(f, "cpp_files_to_run_{role}_{launch}"),
        }
    }
}

const INPUT_ROLES: [&str; 5] = ["mandatory", "cache_key", "declared", "builtin", "prunable"];

const ACTION: usize = MAX_NODES;
const NO_LINK: u16 = u16::MAX;
const MISSING: u8 = 1;
const PRIOR: u8 = 2;
const UNKNOWN: u8 = 4;

struct CoverageNode {
    mask: u8,
    incoming: u16,
}

impl Default for CoverageNode {
    fn default() -> Self {
        Self {
            mask: 0,
            incoming: NO_LINK,
        }
    }
}

struct CoverageLink {
    parent: u16,
    next: u16,
}

/// Writer-side product over the exact descriptor references. Completed earlier
/// definitions are closed, so only fresh references need temporary links.
struct RecipeCoverage {
    nodes: Vec<CoverageNode>,
    links: Vec<CoverageLink>,
    pending: Vec<(u16, u8)>,
    first: usize,
    parent: usize,
    exhausted: bool,
}

impl RecipeCoverage {
    fn fixed_bytes() -> usize {
        (MAX_NODES + 1) * (size_of::<CoverageNode>() + 3 * size_of::<(u16, u8)>())
            + size_of::<Self>()
    }

    fn new(bytes: usize) -> Option<Self> {
        fn reserve<T>(count: usize) -> Option<Vec<T>> {
            let mut rows = Vec::new();
            rows.try_reserve_exact(count).ok()?;
            (rows.capacity() == count).then_some(rows)
        }
        let links = bytes.checked_sub(Self::fixed_bytes())? / size_of::<CoverageLink>();
        // A u16 index is sufficient for every definition and link. The
        // largest index is reserved for a missing link.
        let links = reserve(links.min(NO_LINK as usize))?;
        let mut nodes = reserve(MAX_NODES + 1)?;
        nodes.resize_with(MAX_NODES + 1, CoverageNode::default);
        Some(Self {
            nodes,
            links,
            pending: reserve(3 * (MAX_NODES + 1))?,
            first: 0,
            parent: ACTION,
            exhausted: false,
        })
    }

    fn begin(&mut self, first: usize) {
        self.first = first;
        self.parent = ACTION;
        self.nodes[ACTION] = CoverageNode::default();
        self.links.clear();
        self.pending.clear();
        self.exhausted = false;
    }

    fn reference(&mut self, child: usize) {
        if child < self.first {
            let child = self.nodes[child].mask;
            if child != 0 {
                self.nodes[self.parent].mask |= child | PRIOR;
            }
        } else if self.links.len() == self.links.capacity() {
            self.exhausted = true;
        } else {
            let node = &mut self.nodes[child];
            self.links.push(CoverageLink {
                parent: self.parent as u16,
                next: node.incoming,
            });
            node.incoming = (self.links.len() - 1) as u16;
        }
    }

    fn finish(&mut self, end: usize) {
        if self.exhausted {
            for node in &mut self.nodes[self.first..end] {
                node.mask = UNKNOWN;
            }
            self.nodes[ACTION].mask = UNKNOWN;
            return;
        }
        for id in self.first..end {
            let mask = self.nodes[id].mask;
            if mask != 0 {
                self.pending.push((id as u16, mask));
            }
        }
        // Each bit changes at most once per node. Propagation tolerates
        // arbitrary ordinal order and needs no recursive re-walk.
        let mut cursor = 0;
        while let Some(&(id, bits)) = self.pending.get(cursor) {
            cursor += 1;
            let mut link = self.nodes[id as usize].incoming;
            while link != NO_LINK {
                let edge = &self.links[link as usize];
                let node = &mut self.nodes[edge.parent as usize];
                let added = bits & !node.mask;
                if added != 0 {
                    node.mask |= added;
                    self.pending.push((edge.parent, added));
                }
                link = edge.next;
            }
        }
    }
}

pub(super) struct CppValues {
    nodes: SmallMap<Key, Node>,
    depset_occurrences: SmallMap<AnalysisDepsetOccurrence, ()>,
    written: usize,
    coverage: Option<RecipeCoverage>,
    original: Option<CppOmissionSite>,
    native: Option<CppOmissionSite>,
    files_to_run: Option<CppOmissionSite>,
}

impl CppValues {
    pub(super) fn new() -> Result<Self, GraphReceiptError> {
        let table_bytes = SmallMap::<Key, Node>::storage_bytes_for_capacity(MAX_NODES)
            .zip(SmallMap::<AnalysisDepsetOccurrence, ()>::storage_bytes_for_capacity(MAX_NODES))
            .and_then(|(nodes, occurrences)| nodes.checked_add(occurrences))
            .filter(|&bytes| bytes <= MAX_SCRATCH)
            .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Bytes))?;
        Ok(Self {
            nodes: SmallMap::with_capacity(MAX_NODES),
            depset_occurrences: SmallMap::with_capacity(MAX_NODES),
            written: 0,
            coverage: RecipeCoverage::new(MAX_SCRATCH - table_bytes),
            original: None,
            native: None,
            files_to_run: None,
        })
    }

    pub(super) fn recipe_omission(&self) -> Option<&'static str> {
        let mask = self
            .coverage
            .as_ref()
            .map_or(UNKNOWN, |proof| proof.nodes[ACTION].mask);
        if mask & UNKNOWN != 0 {
            Some("cpp_compile_recipe_proof_unavailable")
        } else if mask & PRIOR != 0 {
            Some("cpp_compile_prior_descriptor")
        } else if mask != 0 {
            Some("cpp_compile_retained_recipe")
        } else {
            None
        }
    }

    fn mark_omission(&mut self) {
        if let Some(proof) = &mut self.coverage {
            proof.nodes[proof.parent].mask |= MISSING;
        }
    }

    pub(super) fn take_omission_sites(&mut self) -> impl Iterator<Item = CppOmissionSite> {
        [
            self.original.take(),
            self.native.take(),
            self.files_to_run.take(),
        ]
        .into_iter()
        .flatten()
    }

    pub(super) fn write(
        &mut self,
        value: GraphReceiptValue<'_>,
        variables: &CcToolchainVariables,
        context: &AnalysisValue,
        input_roles: [&ArtifactInputs; 5],
    ) -> Written {
        if let Some(proof) = &mut self.coverage {
            proof.begin(self.written);
        }
        let result = value.record(1, |row| {
            row.field(1, |value| self.variable_ref(value, variables))?;
            row.field(2, |value| self.value(value, context))?;
            row.field(3, |value| {
                value.sequence(input_roles.len(), |roles| {
                    for (role, inputs) in INPUT_ROLES.into_iter().zip(input_roles) {
                        roles.item(|value| self.input_sources(value, role, inputs))?;
                    }
                    Ok(())
                })
            })?;
            row.field(4, |value| {
                // Flat definitions keep the writer's depth guard for ordinary
                // containment independent of native DAG height. Forward links
                // use the same command-local ordinals as already-written rows.
                value.record(1, |definitions| {
                    while let Some((_, node)) = self.nodes.get_index(self.written) {
                        let node = node.clone();
                        if let Some(proof) = &mut self.coverage {
                            proof.parent = self.written;
                        }
                        definitions.field(self.written as u16 + 1, |value| {
                            self.definition(value, &node)
                        })?;
                        self.written += 1;
                    }
                    Ok(())
                })
            })
        });
        if result.is_ok()
            && let Some(proof) = &mut self.coverage
        {
            proof.finish(self.written);
        }
        result
    }

    fn input_sources(
        &mut self,
        value: GraphReceiptValue<'_>,
        role: &'static str,
        inputs: &ArtifactInputs,
    ) -> Written {
        value.sequence(inputs.sources().len(), |sources| {
            for input in inputs.sources() {
                sources.item(|value| match input {
                    // The declaration receipt binds this role and source
                    // ordinal to its exact single artifact already.
                    ArtifactInputSource::Direct(_) => value.record(1, |_| Ok(())),
                    ArtifactInputSource::Depset(inputs) => value.record(2, |row| {
                        row.field(1, |value| {
                            self.depset_ref(value, inputs.retained_depset().clone())
                        })
                    }),
                    // Preserve the file DAG even for synthetic provider
                    // roles. Launch/support semantics remain unprojected.
                    ArtifactInputSource::FilesToRun(provider) => {
                        self.mark_omission();
                        let support = provider.support.is_some();
                        self.files_to_run.get_or_insert_with(|| {
                            let launch = match (provider.executable().is_some(), support) {
                                (true, true) => "both",
                                (true, false) => "executable",
                                (false, true) => "support",
                                (false, false) => "neither",
                            };
                            CppOmissionSite::FilesToRun { role, launch }
                        });
                        value.record(3, |row| {
                            row.field(1, |value| self.depset_ref(value, provider.files().clone()))?;
                            row.field(2, |value| value.boolean(support))
                        })
                    }
                })?;
            }
            Ok(())
        })
    }

    fn node_ref(&mut self, value: GraphReceiptValue<'_>, key: Key, node: Node) -> Written {
        let id = match self.nodes.get_index_of(&key) {
            Some(id) => {
                if let Node::Variable(new) = &node {
                    let (_, Node::Variable(old)) =
                        self.nodes.get_index(id).expect("indexed variable")
                    else {
                        unreachable!("variable key stores variable")
                    };
                    if !same_variable_body(new, old) {
                        return Err(GraphReceiptError::Unsupported(
                            "C++ variable occurrence bodies",
                        ));
                    }
                }
                id
            }
            None => {
                let id = self.nodes.len();
                if id == MAX_NODES {
                    return Err(GraphReceiptError::Limit(GraphReceiptLimit::Rows));
                }
                self.nodes.insert(key, node);
                id
            }
        };
        if let Some(proof) = &mut self.coverage {
            proof.reference(id);
        }
        value.record(1, |row| row.field(1, |value| value.u32(id as u32)))
    }

    fn variable_ref(
        &mut self,
        value: GraphReceiptValue<'_>,
        vars: &CcToolchainVariables,
    ) -> Written {
        self.node_ref(
            value,
            Key::Variable(vars.occurrence().clone()),
            Node::Variable(vars.clone()),
        )
    }

    fn header_ref(&mut self, value: GraphReceiptValue<'_>, header: &CcHeaderInfo) -> Written {
        self.node_ref(
            value,
            Key::Header(header.occurrence().clone()),
            Node::Header(header.clone()),
        )
    }

    fn depset_ref(&mut self, value: GraphReceiptValue<'_>, depset: AnalysisDepset) -> Written {
        self.node_ref(
            value,
            Key::Depset(depset.node_identity()),
            Node::Depset(depset),
        )
    }

    fn value(&mut self, value: GraphReceiptValue<'_>, retained: &AnalysisValue) -> Written {
        if let Some(origin) = retained.original_origin() {
            return self.node_ref(
                value,
                Key::Original(origin.identity()),
                Node::Original(origin.clone()),
            );
        }
        if let Some(key) = retained.container_identity() {
            return self.node_ref(
                value,
                Key::Container(key),
                Node::Container(retained.clone()),
            );
        }
        use AnalysisValueKind as Kind;
        match retained.kind() {
            Kind::None => value.absent(),
            Kind::Boolean(boolean) => value.boolean(boolean),
            Kind::String(text) => value.text(text),
            Kind::Number(AnalysisNumber::Integer(integer)) => value.record(2, |row| {
                row.field(1, |value| value.boolean(integer.is_negative()))?;
                row.field(2, |value| value.bytes(integer.magnitude()))
            }),
            Kind::Number(AnalysisNumber::Float(bits)) => {
                value.record(3, |row| row.field(1, |value| value.u64(*bits)))
            }
            Kind::Artifact(
                artifact @ (AnalysisArtifact::Source(_) | AnalysisArtifact::Derived { .. }),
            ) => value.record(4, |row| {
                row.field(1, |value| write_field_artifact(value, artifact))
            }),
            Kind::Label(label) => {
                value.record(5, |row| row.field(1, |value| write_label(value, label)))
            }
            Kind::Provider(provider)
                if matches!(provider.identity(), ProviderIdentity::User(_)) =>
            {
                value.record(6, |row| {
                    row.field(1, |value| {
                        write_provider_identity(value, provider.identity())
                    })?;
                    row.field(2, |value| value.boolean(provider.has_schema()))?;
                    row.field(3, |value| {
                        self.named(
                            value,
                            provider
                                .fields()
                                .iter()
                                .map(|(name, child)| (name.as_str(), child)),
                        )
                    })
                })
            }
            Kind::CcToolchainVariables(vars) => self.variable_ref(value, vars),
            Kind::CcHeaderInfo(header) => self.header_ref(value, header),
            Kind::Depset(depset) => self.depset_ref(value, depset.clone()),
            // Typed omission marker for values without a registered codec here.
            kind => {
                let value_type = retained.value_type().as_str();
                let site = match kind {
                    Kind::Provider(_) => "provider",
                    _ => value_type,
                };
                self.native.get_or_insert(CppOmissionSite::Native(site));
                self.mark_omission();
                value.record(7, |row| row.field(1, |value| value.text(value_type)))
            }
        }
    }

    fn definition(&mut self, value: GraphReceiptValue<'_>, node: &Node) -> Written {
        match node {
            Node::Variable(vars) => self.variable(value, vars),
            Node::Container(container) => self.container(value, container),
            Node::Depset(depset) => self.depset(value, depset),
            Node::Header(header) => self.header(value, header),
            // Keep original descriptor references but omit their sealed payloads.
            Node::Original(origin) => {
                let value_type = origin.value_type().as_str();
                let site = match origin.node() {
                    PublishedNode::Provider(_) => "provider",
                    PublishedNode::SourceArtifact(_) => "source_artifact",
                    _ => value_type,
                };
                self.original.get_or_insert(CppOmissionSite::Original(site));
                self.mark_omission();
                value.record(8, |row| row.field(1, |value| value.text(value_type)))
            }
        }
    }

    fn named<'a>(
        &mut self,
        value: GraphReceiptValue<'_>,
        fields: impl ExactSizeIterator<Item = (&'a str, &'a AnalysisValue)>,
    ) -> Written {
        value.sequence(fields.len(), |items| {
            for (name, child) in fields {
                items.item(|value| {
                    value.record(1, |row| {
                        row.field(1, |value| value.text(name))?;
                        row.field(2, |value| self.value(value, child))
                    })
                })?;
            }
            Ok(())
        })
    }

    fn sequence(&mut self, value: GraphReceiptValue<'_>, values: &[AnalysisValue]) -> Written {
        value.sequence(values.len(), |items| {
            for child in values {
                items.item(|value| self.value(value, child))?;
            }
            Ok(())
        })
    }

    fn variable(&mut self, value: GraphReceiptValue<'_>, vars: &CcToolchainVariables) -> Written {
        let vars = vars.model();
        value.record(1, |row| {
            row.field(1, |value| {
                value.u32(match vars.kind {
                    CcVariablesKind::Map => 1,
                    CcVariablesKind::Single => 2,
                })
            })?;
            row.field(2, |value| match &vars.parent {
                Some(parent) => value.present(|value| self.variable_ref(value, parent)),
                None => value.absent(),
            })?;
            row.field(3, |value| {
                self.named(
                    value,
                    vars.locals
                        .iter()
                        .map(|(name, child)| (name.as_str(), child)),
                )
            })?;
            row.field(4, |value| {
                value.sequence(vars.cache.len(), |items| {
                    for (name, entry) in &vars.cache {
                        items.item(|value| {
                            value.record(1, |row| {
                                row.field(1, |value| value.text(name))?;
                                row.field(2, |value| match entry {
                                    CcVariableCacheEntry::Value(child) => value.record(1, |row| {
                                        row.field(1, |value| self.value(value, child))
                                    }),
                                    CcVariableCacheEntry::Sequence(children) => value
                                        .record(2, |row| {
                                            row.field(1, |value| self.sequence(value, children))
                                        }),
                                    CcVariableCacheEntry::Missing => value.absent(),
                                    CcVariableCacheEntry::Error(message) => value
                                        .record(3, |row| row.field(1, |value| value.text(message))),
                                })
                            })
                        })?;
                    }
                    Ok(())
                })
            })
        })
    }

    fn container(&mut self, value: GraphReceiptValue<'_>, container: &AnalysisValue) -> Written {
        match container.kind() {
            AnalysisValueKind::List(children) => value.record(2, |row| {
                row.field(1, |value| self.sequence(value, children))
            }),
            AnalysisValueKind::Tuple(children) => value.record(3, |row| {
                row.field(1, |value| self.sequence(value, children))
            }),
            AnalysisValueKind::Dictionary(entries) => value.record(4, |row| {
                row.field(1, |value| {
                    value.sequence(entries.len(), |items| {
                        for (key, child) in entries {
                            items.item(|value| {
                                value.record(1, |row| {
                                    row.field(1, |value| self.value(value, key))?;
                                    row.field(2, |value| self.value(value, child))
                                })
                            })?;
                        }
                        Ok(())
                    })
                })
            }),
            AnalysisValueKind::Struct(fields) => value.record(5, |row| {
                row.field(1, |value| {
                    self.named(
                        value,
                        fields.iter().map(|(name, child)| (name.as_str(), child)),
                    )
                })
            }),
            _ => unreachable!("container key requires a native container"),
        }
    }

    fn depset(&mut self, value: GraphReceiptValue<'_>, depset: &AnalysisDepset) -> Written {
        let occurrence = depset.occurrence();
        let occurrence = match self.depset_occurrences.get_index_of(&occurrence) {
            Some(id) => id,
            None => {
                let id = self.depset_occurrences.len();
                if id == MAX_NODES {
                    return Err(GraphReceiptError::Limit(GraphReceiptLimit::Rows));
                }
                self.depset_occurrences.insert(occurrence, ());
                id
            }
        };
        value.record(6, |row| {
            row.field(1, |value| value.u32(occurrence as u32))?;
            row.field(2, |value| {
                value.u32(match depset.order() {
                    DepsetOrder::Default => 1,
                    DepsetOrder::Postorder => 2,
                    DepsetOrder::Preorder => 3,
                    DepsetOrder::Topological => 4,
                })
            })?;
            row.field(3, |value| value.text(depset.element_type().as_str()))?;
            row.field(4, |value| {
                let successors = depset.successors();
                value.sequence(successors.len(), |items| {
                    for successor in successors {
                        items.item(|value| match successor {
                            AnalysisDepsetSuccessor::Direct(child) => value
                                .record(1, |row| row.field(1, |value| self.value(value, child))),
                            AnalysisDepsetSuccessor::Transitive(child) => value.record(2, |row| {
                                row.field(1, |value| self.depset_ref(value, child))
                            }),
                        })?;
                    }
                    Ok(())
                })
            })
        })
    }

    fn header(&mut self, value: GraphReceiptValue<'_>, header: &CcHeaderInfo) -> Written {
        let header = header.model();
        value.record(7, |row| {
            for (index, file) in [
                &header.header_module,
                &header.pic_header_module,
                &header.separate_module,
                &header.separate_pic_module,
            ]
            .into_iter()
            .enumerate()
            {
                row.field(index as u16 + 1, |value| match file {
                    Some(file) => value.present(|value| write_field_artifact(value, file)),
                    None => value.absent(),
                })?;
            }
            for (index, files) in [
                &header.modular_public_headers,
                &header.modular_private_headers,
                &header.textual_headers,
                &header.separate_module_headers,
            ]
            .into_iter()
            .enumerate()
            {
                row.field(index as u16 + 5, |value| {
                    value.sequence(files.len(), |items| {
                        for file in files {
                            items.item(|value| write_field_artifact(value, file))?;
                        }
                        Ok(())
                    })
                })?;
            }
            row.field(9, |value| {
                value.sequence(header.deps.len(), |items| {
                    for child in &header.deps {
                        items.item(|value| self.header_ref(value, child))?;
                    }
                    Ok(())
                })
            })
        })
    }
}

#[test]
fn cpp_value_omissions_record_first_sites_during_existing_definition_walk() {
    use std::sync::Arc;

    use slug_build_api_v2::AnalysisArtifactRoot;
    use slug_build_api_v2::FilesToRunProvider;
    use slug_build_api_v2::cc_variables::CcVariablesModel;
    use slug_build_api_v2::published_value::PublishedOriginalBinding;
    use slug_build_api_v2::published_value::PublishedRootSlot;
    use slug_build_api_v2::published_value::PublishedValueArena;
    use slug_build_api_v2::published_value::PublishedValueArenaBuilder;
    use slug_identity_v2::CanonicalLabel;
    use slug_query_v2::receipt::GraphReceiptLimits;
    use slug_query_v2::receipt::GraphReceiptVerb;
    use slug_query_v2::receipt::GraphReceiptWriter;

    #[derive(Debug)]
    struct Originals;
    impl PublishedOriginalBinding for Originals {
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }

        fn root_count(&self) -> usize {
            1
        }

        fn imported_arenas(&self) -> &[PublishedValueArena] {
            &[]
        }
    }

    let mut builder = PublishedValueArenaBuilder::new();
    let node = builder.reserve().unwrap();
    let empty = builder.append_edges(&[]).unwrap();
    builder.set_node(node, PublishedNode::List(empty)).unwrap();
    builder
        .set_original_slot(node, PublishedRootSlot::new(0).unwrap())
        .unwrap();
    let arena = builder.seal(Arc::new(Originals)).unwrap();
    let original = AnalysisValue::with_original_origin(
        AnalysisValue::list(Vec::new()),
        arena.value(node).unwrap(),
    )
    .unwrap();
    let executable = CanonicalLabel::parse("@@//:compiler").unwrap();
    let context = AnalysisValue::tuple(vec![
        original,
        AnalysisValue::artifact_root(AnalysisArtifactRoot::Source(
            executable.package().repo().clone(),
        )),
    ]);
    let vars = CcToolchainVariables::new(CcVariablesModel {
        kind: CcVariablesKind::Map,
        occurrence: CcVariablesOccurrence::new(),
        parent: None,
        locals: Box::new([]),
        cache: Box::new([]),
    });
    let empty = ArtifactInputs::new(Vec::new());
    let input = ArtifactInputs::new(vec![ArtifactInputSource::FilesToRun(
        FilesToRunProvider::single_executable_without_support(AnalysisArtifact::Source(executable)),
    )]);
    let fresh_parent = AnalysisValue::tuple(vec![context.clone()]);
    let complete = AnalysisValue::tuple(vec![AnalysisValue::boolean(true)]);
    let capture = |with_proof: bool| {
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Aquery,
            "cpp_omission_sites_test",
            GraphReceiptLimits::new(4, 1024, 8192, 16),
        )
        .unwrap();
        let mut values = CppValues::new().unwrap();
        if !with_proof {
            values.coverage = None;
        }
        let files_to_run = CppOmissionSite::FilesToRun {
            role: "cache_key",
            launch: "executable",
        };
        for (ordinal, context, cache_key, expected_sites, omission) in [
            (
                1,
                &context,
                &input,
                &[
                    CppOmissionSite::Original("list"),
                    CppOmissionSite::Native("root"),
                    files_to_run,
                ][..],
                Some("cpp_compile_retained_recipe"),
            ),
            (
                2,
                &context,
                &empty,
                &[][..],
                Some("cpp_compile_prior_descriptor"),
            ),
            (
                3,
                &fresh_parent,
                &empty,
                &[][..],
                Some("cpp_compile_prior_descriptor"),
            ),
            (4, &complete, &empty, &[][..], None),
        ] {
            writer
                .record(ordinal, |row| {
                    row.field(1, |value| {
                        values.write(
                            value,
                            &vars,
                            context,
                            [&empty, cache_key, &empty, &empty, &empty],
                        )
                    })
                })
                .unwrap();
            assert_eq!(
                values.take_omission_sites().collect::<Vec<_>>(),
                expected_sites
            );
            assert_eq!(
                values.recipe_omission(),
                if with_proof {
                    omission
                } else {
                    Some("cpp_compile_recipe_proof_unavailable")
                }
            );
        }
        writer.finish().unwrap()
    };
    assert_eq!(capture(true), capture(false));
}

#[test]
fn cpp_recipe_coverage_link_boundary_preserves_existing_proofs() {
    let bytes = RecipeCoverage::fixed_bytes() + size_of::<CoverageLink>();
    assert!(RecipeCoverage::new(RecipeCoverage::fixed_bytes() - 1).is_none());
    let mut proof = RecipeCoverage::new(bytes).unwrap();
    proof.begin(0);
    proof.reference(0);
    proof.nodes[0].mask = MISSING;
    proof.finish(1);
    assert_eq!(proof.nodes[ACTION].mask, MISSING);
    assert_eq!(proof.links.len(), 1);

    // The additional edge makes only this proof unavailable. The existing
    // definition remains known and is checked on a later independent row.
    proof.begin(1);
    proof.reference(1);
    proof.reference(2);
    proof.finish(3);
    assert_eq!(proof.nodes[ACTION].mask, UNKNOWN);
    assert_eq!(proof.nodes[1].mask, UNKNOWN);
    assert_eq!(proof.nodes[0].mask, MISSING);

    proof.begin(3);
    proof.reference(0);
    proof.finish(3);
    assert_eq!(proof.nodes[ACTION].mask, MISSING | PRIOR);
    proof.begin(3);
    proof.reference(1);
    proof.finish(3);
    assert_eq!(proof.nodes[ACTION].mask, UNKNOWN | PRIOR);
}

#[test]
fn cpp_values_reuses_independently_lowered_empty_variables() {
    use slug_build_api_v2::cc_variables::CcVariablesModel;
    use slug_query_v2::receipt::GraphReceiptLimits;
    use slug_query_v2::receipt::GraphReceiptVerb;
    use slug_query_v2::receipt::GraphReceiptWriter;

    let occurrence = CcVariablesOccurrence::new();
    let lower = |occurrence,
                 cache: Box<
        [(
            compact_str::CompactString,
            CcVariableCacheEntry<AnalysisValue>,
        )],
    >| {
        CcToolchainVariables::new(CcVariablesModel {
            kind: CcVariablesKind::Map,
            occurrence,
            parent: None,
            locals: Box::new([]),
            cache,
        })
    };
    let first = lower(occurrence.clone(), Box::new([]));
    let independently_lowered = lower(occurrence.clone(), Box::new([]));
    assert_eq!(first.occurrence(), independently_lowered.occurrence());
    assert!(!std::ptr::eq(first.model(), independently_lowered.model()));

    let capture = |second: &CcToolchainVariables| -> Result<_, GraphReceiptError> {
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Aquery,
            "cpp_empty_variables_test",
            GraphReceiptLimits::new(2, 512, 8192, 16),
        )?;
        let mut values = CppValues::new()?;
        let empty_inputs = ArtifactInputs::new(Vec::new());
        for (tag, root) in [(1, &first), (2, second)] {
            writer.record(tag, |row| {
                row.field(1, |value| {
                    values.write(value, root, &AnalysisValue::none(), [&empty_inputs; 5])
                })
            })?;
        }
        Ok((writer.finish()?.sha256, values.written))
    };
    let shared = capture(&first).unwrap();
    assert_eq!(shared.1, 1);
    assert_eq!(capture(&independently_lowered).unwrap(), shared);
    let distinct = lower(CcVariablesOccurrence::new(), Box::new([]));
    let (different_digest, definitions) = capture(&distinct).unwrap();
    assert_eq!(definitions, 2);
    assert_ne!(different_digest, shared.0);

    let changed = lower(
        occurrence,
        Box::new([("probe".into(), CcVariableCacheEntry::Missing)]),
    );
    assert_eq!(
        capture(&changed).unwrap_err(),
        GraphReceiptError::Unsupported("C++ variable occurrence bodies"),
    );
}

#[test]
fn cpp_values_digest_tracks_shared_aliases_and_typed_cache_entries() {
    use slug_build_api_v2::ProviderId;
    use slug_build_api_v2::ProviderOccurrence;
    use slug_build_api_v2::cc_variables::CcVariablesModel;
    use slug_query_v2::receipt::GraphReceiptLimits;
    use slug_query_v2::receipt::GraphReceiptVerb;
    use slug_query_v2::receipt::GraphReceiptWriter;

    let capture = |share, error| {
        let list = || AnalysisValue::list(vec![AnalysisValue::string("same")]);
        let local = list();
        let parent = CcToolchainVariables::new(CcVariablesModel {
            kind: CcVariablesKind::Single,
            occurrence: CcVariablesOccurrence::new(),
            parent: None,
            locals: Box::new([]),
            cache: Box::new([]),
        });
        let vars = CcToolchainVariables::new(CcVariablesModel {
            kind: CcVariablesKind::Map,
            occurrence: CcVariablesOccurrence::new(),
            parent: Some(parent.clone()),
            locals: Box::new([("shared".into(), local.clone())]),
            cache: Box::new([(
                "probe".into(),
                if error {
                    CcVariableCacheEntry::Error("unavailable".into())
                } else {
                    CcVariableCacheEntry::Missing
                },
            )]),
        });
        let context = AnalysisValue::provider(ProviderOccurrence::new(
            ProviderIdentity::user(
                ProviderId::new(
                    "@@rules_cc+//cc/private:cc_info.bzl",
                    "CcCompilationContextInfo",
                )
                .unwrap(),
            ),
            [
                ("child", if share { local } else { list() }),
                ("parent", AnalysisValue::cc_toolchain_variables(parent)),
            ],
        ));
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Aquery,
            "cpp_values_test",
            GraphReceiptLimits::new(2, 4096, 1 << 20, 16),
        )
        .unwrap();
        let mut values = CppValues::new().unwrap();
        let empty_inputs = ArtifactInputs::new(Vec::new());
        for ordinal in 1..=2 {
            writer
                .record(ordinal, |row| {
                    row.field(1, |value| {
                        values.write(value, &vars, &context, [&empty_inputs; 5])
                    })
                })
                .unwrap();
            assert_eq!(values.nodes.len(), if share { 3 } else { 4 });
            assert_eq!(values.written, values.nodes.len());
        }
        writer.finish().unwrap().sha256
    };
    assert_eq!(capture(true, false), capture(true, false));
    assert_ne!(capture(true, false), capture(false, false));
    assert_ne!(capture(true, false), capture(true, true));
}
