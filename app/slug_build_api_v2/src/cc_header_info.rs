//! Owned C++ HeaderInfo DAG. Public value identity is occurrence-based;
//! publication compares complete payloads and the shared graph's alias topology.
use std::hash::Hash;
use std::hash::Hasher;
use std::mem::size_of;
use std::num::NonZeroU32;
use std::sync::Arc;
use std::sync::atomic::AtomicU32;
use std::sync::atomic::Ordering::Relaxed;

use allocative::Allocative;
use dupe::Dupe;
use starlark_map::small_set::SmallSet;

use crate::AnalysisArtifact;
use crate::analysis_value::PublicationEqState;

#[cfg(test)]
mod tests;

#[derive(Debug, Default, Allocative)]
pub struct CcHeaderInfoInput {
    pub header_module: Option<AnalysisArtifact>,
    pub pic_header_module: Option<AnalysisArtifact>,
    pub modular_public_headers: Box<[AnalysisArtifact]>,
    pub modular_private_headers: Box<[AnalysisArtifact]>,
    pub textual_headers: Box<[AnalysisArtifact]>,
    pub separate_module_headers: Box<[AnalysisArtifact]>,
    pub separate_module: Option<AnalysisArtifact>,
    pub separate_pic_module: Option<AnalysisArtifact>,
    pub deps: Box<[CcHeaderInfo]>,
}

#[derive(Debug, Clone, Dupe, Allocative)]
pub struct CcHeaderInfo {
    occurrence: CcHeaderInfoOccurrence,
}

#[derive(Debug, Allocative)]
struct CcHeaderInfoData {
    model: CcHeaderInfoInput,
    dependency_references: u32,
    dependency_proof: u32,
}

const DEPENDENCY_ORDINAL_BITS: u32 = 24;
const DEPENDENCY_ORDINAL_MASK: u32 = (1 << DEPENDENCY_ORDINAL_BITS) - 1;
const INLINE_DEPENDENCY_BRANCHES: usize = (u32::BITS - DEPENDENCY_ORDINAL_BITS) as usize;

#[cfg(target_pointer_width = "64")]
const _: () = assert!(size_of::<CcHeaderInfoData>() == size_of::<(CcHeaderInfoInput, u32)>());
const _: () = assert!(size_of::<CcHeaderInfo>() == size_of::<usize>());

impl CcHeaderInfo {
    /// Mirrors Bazel HeaderInfo.create. Host policy is supplied by the observed
    /// caller, never inferred from target configuration or ambient process state.
    pub fn create(
        mut input: CcHeaderInfoInput,
        windows_host: bool,
        merged_deps: &[Self],
    ) -> Result<Self, String> {
        for (name, module) in [
            ("header_module", &input.header_module),
            ("pic_header_module", &input.pic_header_module),
            ("separate_module", &input.separate_module),
            ("separate_pic_module", &input.separate_pic_module),
        ] {
            if matches!(module, Some(AnalysisArtifact::Source(_))) {
                return Err(format!("{name} requires a derived File or None"));
            }
        }
        if (input.separate_module.is_some() && input.header_module.is_none())
            || (input.separate_pic_module.is_some() && input.pic_header_module.is_none())
        {
            return Err("Separate module cannot be used without main module".to_owned());
        }
        let mut textual: SmallSet<_> = input.textual_headers.into_iter().collect();
        let mut public = SmallSet::new();
        let mut private = SmallSet::new();
        for (headers, modular) in [
            (input.modular_public_headers, &mut public),
            (input.modular_private_headers, &mut private),
        ] {
            for header in headers {
                let path = header.path();
                let suffix = path.get(path.len().saturating_sub(4)..).unwrap_or("");
                let is_textual = if windows_host {
                    suffix.eq_ignore_ascii_case(".inc")
                } else {
                    suffix == ".inc"
                };
                if is_textual {
                    textual.insert(header);
                } else {
                    modular.insert(header);
                }
            }
        }
        for dep in merged_deps {
            for (headers, set) in [
                (&dep.model().modular_public_headers, &mut public),
                (&dep.model().modular_private_headers, &mut private),
                (&dep.model().textual_headers, &mut textual),
            ] {
                for header in headers {
                    set.insert(header.clone());
                }
            }
        }
        input.modular_public_headers = public.into_iter().collect();
        input.modular_private_headers = private.into_iter().collect();
        input.textual_headers = textual.into_iter().collect();
        // Count each incoming dependency reference, even when two references
        // reach the same occurrence. Counts above the publication limit can
        // saturate while the unexpanded value remains usable by analysis.
        let direct = u32::try_from(input.deps.len()).unwrap_or(u32::MAX);
        let mut dependency_references = direct;
        let mut branches = 0u32;
        let inline_branches = input.deps.len() <= INLINE_DEPENDENCY_BRANCHES;
        for (index, dep) in input.deps.iter().enumerate() {
            let references = dep.dependency_references();
            dependency_references = dependency_references.saturating_add(references);
            if inline_branches && references != 0 {
                branches |= 1 << index;
            }
        }
        let dependency_ordinal = if (1..=u32::from(u8::MAX)).contains(&direct) {
            static NEXT_ORDINAL: AtomicU32 = AtomicU32::new(1);
            NEXT_ORDINAL
                .fetch_update(Relaxed, Relaxed, |next| {
                    (next <= DEPENDENCY_ORDINAL_MASK).then_some(next + 1)
                })
                .unwrap_or(0)
        } else {
            0
        };
        Ok(Self {
            // The same allocation guards both the occurrence and its proof.
            occurrence: CcHeaderInfoOccurrence(Arc::new(CcHeaderInfoData {
                model: input,
                dependency_references,
                dependency_proof: dependency_ordinal | (branches << DEPENDENCY_ORDINAL_BITS),
            })),
        })
    }

    pub fn with_deps(
        &self,
        deps: Box<[Self]>,
        merged_deps: &[Self],
        windows_host: bool,
    ) -> Result<Self, String> {
        let model = self.model();
        Self::create(
            CcHeaderInfoInput {
                header_module: model.header_module.clone(),
                pic_header_module: model.pic_header_module.clone(),
                modular_public_headers: model.modular_public_headers.clone(),
                modular_private_headers: model.modular_private_headers.clone(),
                textual_headers: model.textual_headers.clone(),
                separate_module_headers: model.separate_module_headers.clone(),
                separate_module: model.separate_module.clone(),
                separate_pic_module: model.separate_pic_module.clone(),
                deps,
            },
            windows_host,
            merged_deps,
        )
    }

    pub fn model(&self) -> &CcHeaderInfoInput {
        &self.occurrence.0.model
    }

    pub(crate) fn model_bytes() -> usize {
        size_of::<CcHeaderInfoData>()
    }

    pub(crate) fn dependency_references(&self) -> u32 {
        self.occurrence.0.dependency_references
    }

    pub(crate) fn dependency_ordinal(&self) -> Option<NonZeroU32> {
        NonZeroU32::new(self.occurrence.0.dependency_proof & DEPENDENCY_ORDINAL_MASK)
    }

    /// Positions of children with outgoing dependency references in a short
    /// slice. The immutable model keeps every child in its original order.
    pub(crate) fn dependency_branch_bits(&self) -> Option<u32> {
        (self.model().deps.len() <= INLINE_DEPENDENCY_BRANCHES)
            .then_some(self.occurrence.0.dependency_proof >> DEPENDENCY_ORDINAL_BITS)
    }

    pub fn occurrence(&self) -> &CcHeaderInfoOccurrence {
        &self.occurrence
    }

    pub(crate) fn publication_eq_with(&self, other: &Self, state: &mut PublicationEqState) -> bool {
        let mut pending = vec![(self, other)];
        while let Some((left, right)) = pending.pop() {
            match state
                .enter_header_info_pair(left.occurrence.pointer(), right.occurrence.pointer())
            {
                Err(()) => return false,
                Ok(false) => continue,
                Ok(true) => {}
            }
            let left = left.model();
            let right = right.model();
            if left.header_module != right.header_module
                || left.pic_header_module != right.pic_header_module
                || left.separate_module != right.separate_module
                || left.separate_pic_module != right.separate_pic_module
                || left.modular_public_headers != right.modular_public_headers
                || left.modular_private_headers != right.modular_private_headers
                || left.textual_headers != right.textual_headers
                || left.separate_module_headers != right.separate_module_headers
                || left.deps.len() != right.deps.len()
            {
                return false;
            }
            pending.extend(left.deps.iter().zip(&right.deps));
        }
        true
    }
}

impl PartialEq for CcHeaderInfo {
    fn eq(&self, other: &Self) -> bool {
        self.occurrence == other.occurrence
    }
}
impl Eq for CcHeaderInfo {}
impl Hash for CcHeaderInfo {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.occurrence.hash(state);
    }
}

#[derive(Debug, Clone, Dupe, Allocative)]
pub struct CcHeaderInfoOccurrence(Arc<CcHeaderInfoData>);
impl CcHeaderInfoOccurrence {
    pub fn new() -> Self {
        Self(Arc::new(CcHeaderInfoData {
            model: CcHeaderInfoInput::default(),
            dependency_references: 0,
            dependency_proof: 0,
        }))
    }
    pub(crate) fn pointer(&self) -> usize {
        Arc::as_ptr(&self.0) as usize
    }
}
impl Default for CcHeaderInfoOccurrence {
    fn default() -> Self {
        Self::new()
    }
}
impl PartialEq for CcHeaderInfoOccurrence {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for CcHeaderInfoOccurrence {}
impl Hash for CcHeaderInfoOccurrence {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.pointer().hash(state);
    }
}
