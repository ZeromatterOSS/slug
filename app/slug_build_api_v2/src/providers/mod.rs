/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file in the root directory
 * of this source tree. You may select, at your option, one of the
 * above-listed licenses.
 */

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::hash::Hash;
use std::hash::Hasher;
use std::num::NonZeroU32;
use std::sync::Arc;
use std::sync::atomic::AtomicU32;
use std::sync::atomic::Ordering::Relaxed;

use allocative::Allocative;
use compact_str::CompactString;
use dupe::Dupe;
use starlark_map::small_map::SmallMap;

use crate::actions::ActionOutputKind;
use crate::analysis_value::AnalysisArtifact;
use crate::analysis_value::AnalysisDepset;
use crate::analysis_value::AnalysisValue;
use crate::analysis_value::AnalysisValueKind;
use crate::analysis_value::AnalysisValueType;
use crate::analysis_value::ProviderIdentity;
use crate::analysis_value::ProviderOccurrence;
use crate::analysis_value::PublicationEqState;
use crate::depset::Depset;
use crate::depset::DepsetOrder;

mod output_group;

pub use output_group::OutputGroupInfo;

pub use crate::run_environment_info::RunEnvironmentInfo;

pub type FileDepset = Depset<String>;

#[derive(Debug, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Allocative)]
pub struct ProviderName(CompactString);

impl ProviderName {
    pub fn new(name: impl Into<String>) -> Result<Self, ProviderError> {
        let name = name.into();
        if name.is_empty() {
            return Err(ProviderError::EmptyProviderName);
        }
        Ok(Self(name.into()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ProviderName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<&str> for ProviderName {
    type Error = ProviderError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub enum ProviderError {
    EmptyProviderName,
    DuplicateProvider {
        name: ProviderName,
    },
    MissingDefaultInfo,
    InvalidDefaultInfoFiles {
        element_type: AnalysisValueType,
    },
    InvalidDefaultInfoArtifactKind {
        kind: ActionOutputKind,
    },
    InvalidOutputGroupIdentity {
        identity: ProviderIdentity,
    },
    InvalidOutputGroupField {
        name: CompactString,
        value_type: AnalysisValueType,
    },
    InvalidOutputGroupFiles {
        name: CompactString,
        element_type: AnalysisValueType,
    },
    DuplicateOutputGroup {
        name: CompactString,
    },
    MissingExecutable,
    FilesToRunAlreadyComplete,
    RunfilesMissingExecutable,
    InvalidFeatureFlagInfoOccurrence,
    InvalidConstraintValueInfoOccurrence,
}

impl fmt::Display for ProviderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyProviderName => f.write_str("provider name must not be empty"),
            Self::DuplicateProvider { name } => write!(f, "provider {name} specified twice"),
            Self::InvalidFeatureFlagInfoOccurrence => f.write_str(
                "FeatureFlagInfo requires a native typed instance, not a generic provider occurrence",
            ),
            Self::InvalidConstraintValueInfoOccurrence => f.write_str(
                "ConstraintValueInfo requires a native typed instance",
            ),
            Self::MissingDefaultInfo => {
                f.write_str("collection did not receive a `DefaultInfo` provider")
            }
            Self::InvalidDefaultInfoFiles { element_type } => write!(
                f,
                "DefaultInfo.files must be a depset of Files, got {element_type:?}"
            ),
            Self::InvalidDefaultInfoArtifactKind { kind } => write!(
                f,
                "DefaultInfo.files contains unsupported {kind:?} artifact"
            ),
            Self::InvalidOutputGroupIdentity { identity } => {
                write!(f, "expected builtin OutputGroupInfo, got {identity:?}")
            }
            Self::InvalidOutputGroupField { name, value_type } => write!(
                f,
                "OutputGroupInfo.{name} must be a depset of Files, got {value_type:?}"
            ),
            Self::InvalidOutputGroupFiles { name, element_type } => write!(
                f,
                "OutputGroupInfo.{name} must be a depset of Files, got depset of {element_type:?}"
            ),
            Self::DuplicateOutputGroup { name } => write!(f, "output group {name} specified twice"),
            Self::MissingExecutable => {
                f.write_str("runfiles support requires an executable FilesToRun provider")
            }
            Self::FilesToRunAlreadyComplete => {
                f.write_str("runfiles support cannot replace a complete FilesToRun provider")
            }
            Self::RunfilesMissingExecutable => {
                f.write_str("runfiles support must contain its owning executable")
            }
        }
    }
}

impl Error for ProviderError {}

/// Structural identity of one exported user provider constructor.
///
/// The source label and exported variable name are both semantic. The shared
/// allocation makes graph-value copies pointer-sized while equality and
/// hashing remain structural.
#[derive(Debug, Clone, Dupe, Eq, PartialEq, Ord, PartialOrd, Hash, Allocative)]
pub struct ProviderId(Arc<ProviderIdData>);

#[derive(Allocative)]
struct ProviderIdData {
    source_label: CompactString,
    exported_name: CompactString,
    // The Arc guards this allocation's publication ordinal.
    backing_ordinal: Option<NonZeroU32>,
}

impl fmt::Debug for ProviderIdData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProviderIdData")
            .field("source_label", &self.source_label)
            .field("exported_name", &self.exported_name)
            .finish()
    }
}

impl ProviderIdData {
    fn fields(&self) -> (&CompactString, &CompactString) {
        (&self.source_label, &self.exported_name)
    }
}

impl PartialEq for ProviderIdData {
    fn eq(&self, other: &Self) -> bool {
        self.fields() == other.fields()
    }
}

impl Eq for ProviderIdData {}

impl PartialOrd for ProviderIdData {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for ProviderIdData {
    fn cmp(&self, other: &Self) -> Ordering {
        self.fields().cmp(&other.fields())
    }
}

impl Hash for ProviderIdData {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.fields().hash(state);
    }
}

impl ProviderId {
    pub fn new(
        source_label: impl Into<CompactString>,
        exported_name: impl Into<CompactString>,
    ) -> Result<Self, ProviderError> {
        let source_label = source_label.into();
        let exported_name = exported_name.into();
        if exported_name.is_empty() {
            return Err(ProviderError::EmptyProviderName);
        }
        static NEXT_ORDINAL: AtomicU32 = AtomicU32::new(1);
        let backing_ordinal = NEXT_ORDINAL
            .fetch_update(Relaxed, Relaxed, |next| next.checked_add(1))
            .ok()
            .and_then(NonZeroU32::new);
        Ok(Self(Arc::new(ProviderIdData {
            source_label,
            exported_name,
            backing_ordinal,
        })))
    }

    pub fn unqualified(exported_name: impl Into<CompactString>) -> Result<Self, ProviderError> {
        Self::new("<unqualified>", exported_name)
    }

    pub fn source_label(&self) -> &str {
        &self.0.source_label
    }

    pub fn exported_name(&self) -> &str {
        &self.0.exported_name
    }

    pub(crate) fn retained_identity_bytes(&self) -> usize {
        std::mem::size_of::<ProviderIdData>()
            + 2 * std::mem::size_of::<usize>()
            + self.0.source_label.capacity()
            + self.0.exported_name.capacity()
    }

    pub(crate) fn storage_identity(&self) -> usize {
        Arc::as_ptr(&self.0) as usize
    }

    pub(crate) fn backing_ordinal(&self) -> Option<NonZeroU32> {
        self.0.backing_ordinal
    }

    /// Text components of the canonical name with its source.
    pub fn display_parts(&self) -> [&str; 3] {
        [self.source_label(), "%", self.exported_name()]
    }
}

impl fmt::Display for ProviderId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for part in self.display_parts() {
            f.write_str(part)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Hash, Allocative)]
pub enum RunfilesConflictPolicy {
    Warn,
    Error,
}

#[derive(Debug, Clone, Allocative)]
pub struct RunfilesSymlink {
    pub path: CompactString,
    pub artifact: AnalysisArtifact,
    occurrence: Arc<()>,
}

impl RunfilesSymlink {
    pub fn new(path: impl Into<CompactString>, artifact: AnalysisArtifact) -> Self {
        Self {
            path: path.into(),
            artifact,
            occurrence: Arc::new(()),
        }
    }

    /// Project a borrowed spelling while preserving the symlink occurrence.
    /// The artifact clone is separate from the caller-owned path copy.
    pub fn try_clone_with_path<E>(
        &self,
        copy: impl FnOnce(&str) -> Result<CompactString, E>,
    ) -> Result<Self, E> {
        Ok(Self {
            path: copy(&self.path)?,
            artifact: self.artifact.clone(),
            occurrence: self.occurrence.dupe(),
        })
    }

    /// Process-local occurrence key, valid while any exact symlink owner is live.
    /// For comparison tables only. Receipts must encode local ordinals.
    #[doc(hidden)]
    pub fn occurrence_key(&self) -> usize {
        Arc::as_ptr(&self.occurrence) as usize
    }

    pub(crate) fn publication_eq(&self, other: &Self) -> bool {
        self.path == other.path && self.artifact == other.artifact
    }
}

impl PartialEq for RunfilesSymlink {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.occurrence, &other.occurrence)
    }
}

impl Eq for RunfilesSymlink {}

impl Hash for RunfilesSymlink {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.occurrence_key().hash(state);
    }
}

pub type RunfilesSymlinkDepset = Depset<RunfilesSymlink>;

#[derive(Debug, Clone, Eq, PartialEq, Allocative)]
pub struct RetainedRunfiles {
    pub files: AnalysisDepset,
    pub symlinks: RunfilesSymlinkDepset,
    pub root_symlinks: RunfilesSymlinkDepset,
    pub empty_filenames: FileDepset,
    pub conflict_policy: RunfilesConflictPolicy,
    pub repository_prefix: CompactString,
}

#[derive(Debug, Clone, Allocative)]
pub struct RunfilesSupport {
    pub runfiles: RetainedRunfiles,
    pub tree: AnalysisArtifact,
    pub input_manifest: AnalysisArtifact,
    pub manifest: Option<AnalysisArtifact>,
    pub repo_mapping_manifest: Option<AnalysisArtifact>,
    /// Executable launch channels, independent of SymlinkTree action environment.
    pub launch_environment: slug_configuration_v2::RetainedActionEnvironment,
}

impl RunfilesSupport {
    pub(crate) fn publication_eq_with(&self, other: &Self, state: &mut PublicationEqState) -> bool {
        self.runfiles.publication_eq_with(&other.runfiles, state)
            && self.tree == other.tree
            && self.input_manifest == other.input_manifest
            && self.manifest == other.manifest
            && self.repo_mapping_manifest == other.repo_mapping_manifest
            && self.launch_environment == other.launch_environment
    }
}

impl PartialEq for RunfilesSupport {
    fn eq(&self, other: &Self) -> bool {
        self.publication_eq_with(other, &mut PublicationEqState::default())
    }
}

impl Eq for RunfilesSupport {}

#[derive(Debug, Clone, Allocative)]
enum FilesToRunContents {
    Files(AnalysisDepset),
    // The tag says that the only direct leaf is an origin-free executable File.
    SingletonExecutable(AnalysisDepset),
    Explicit(Arc<FilesToRunDetails>),
}

#[derive(Debug, Allocative)]
struct FilesToRunDetails {
    files: AnalysisDepset,
    executable: AnalysisArtifact,
}

#[derive(Debug, Clone, Allocative)]
pub struct FilesToRunProvider {
    contents: FilesToRunContents,
    pub support: Option<Arc<RunfilesSupport>>,
}

impl PartialEq for FilesToRunProvider {
    fn eq(&self, other: &Self) -> bool {
        self.parts() == other.parts()
    }
}

impl Eq for FilesToRunProvider {}

impl FilesToRunProvider {
    pub(crate) fn shares_file_view(&self, other: &Self) -> bool {
        self.files().shares_node_with(other.files())
            && self.executable() == other.executable()
            && match (&self.support, &other.support) {
                (None, None) => true,
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                _ => false,
            }
    }

    pub fn empty() -> Self {
        Self::from_files(AnalysisDepset::empty(DepsetOrder::Default))
    }

    pub fn files(&self) -> &AnalysisDepset {
        match &self.contents {
            FilesToRunContents::Files(files) | FilesToRunContents::SingletonExecutable(files) => {
                files
            }
            FilesToRunContents::Explicit(details) => &details.files,
        }
    }

    pub fn executable(&self) -> Option<&AnalysisArtifact> {
        match &self.contents {
            FilesToRunContents::Files(_) => None,
            FilesToRunContents::Explicit(details) => Some(&details.executable),
            FilesToRunContents::SingletonExecutable(_) => {
                match self.executable_file().expect("singleton executable").kind() {
                    AnalysisValueKind::Artifact(artifact) => Some(artifact),
                    _ => unreachable!("singleton executable is a File"),
                }
            }
        }
    }

    pub fn set_executable(&mut self, executable: Option<AnalysisArtifact>) {
        let files = self.files().clone();
        self.contents = match executable {
            Some(executable) => FilesToRunContents::explicit(files, executable),
            None => FilesToRunContents::Files(files),
        };
    }

    /// Borrow the original File value when the executable uses the singleton store.
    pub fn executable_file(&self) -> Option<&AnalysisValue> {
        match &self.contents {
            FilesToRunContents::SingletonExecutable(files) => files.singleton_value(),
            _ => None,
        }
    }

    pub(crate) fn explicit_executable(&self) -> Option<(&AnalysisArtifact, usize)> {
        let FilesToRunContents::Explicit(details) = &self.contents else {
            return None;
        };
        let bytes = std::mem::size_of::<FilesToRunDetails>() + 2 * std::mem::size_of::<usize>();
        Some((&details.executable, bytes))
    }

    pub fn runfiles_manifest(&self) -> Option<&AnalysisArtifact> {
        self.support
            .as_ref()
            .and_then(|support| support.manifest.as_ref())
    }

    pub fn repo_mapping_manifest(&self) -> Option<&AnalysisArtifact> {
        self.support
            .as_ref()
            .and_then(|support| support.repo_mapping_manifest.as_ref())
    }

    pub fn to_occurrence(&self) -> ProviderOccurrence {
        ProviderOccurrence::new(
            ProviderIdentity::builtin("FilesToRunProvider"),
            [
                (
                    "executable",
                    self.executable_file().cloned().unwrap_or_else(|| {
                        self.executable()
                            .cloned()
                            .map(AnalysisValue::artifact)
                            .unwrap_or_else(AnalysisValue::none)
                    }),
                ),
                ("_files_to_run", AnalysisValue::depset(self.files().clone())),
                (
                    "runfiles_manifest",
                    self.runfiles_manifest()
                        .cloned()
                        .map(AnalysisValue::artifact)
                        .unwrap_or_else(AnalysisValue::none),
                ),
                (
                    "repo_mapping_manifest",
                    self.repo_mapping_manifest()
                        .cloned()
                        .map(AnalysisValue::artifact)
                        .unwrap_or_else(AnalysisValue::none),
                ),
            ],
        )
        .with_files_to_run(Arc::new(self.clone()))
    }

    pub fn from_occurrence(value: &ProviderOccurrence) -> Option<Self> {
        Self::borrow_from_occurrence(value).cloned()
    }

    pub fn borrow_from_occurrence(value: &ProviderOccurrence) -> Option<&Self> {
        if !value.identity().is_builtin("FilesToRunProvider") {
            return None;
        }
        value.files_to_run().map(Arc::as_ref)
    }

    fn from_files(files: AnalysisDepset) -> Self {
        Self {
            contents: FilesToRunContents::Files(files),
            support: None,
        }
    }

    fn executable_without_support(files: AnalysisDepset, executable: AnalysisArtifact) -> Self {
        let contents = if files.singleton_value().is_some_and(|value| {
            value.original_origin().is_none()
                && matches!(value.kind(), AnalysisValueKind::Artifact(file) if file == &executable)
        }) {
            FilesToRunContents::SingletonExecutable(files)
        } else {
            FilesToRunContents::explicit(files, executable)
        };
        Self {
            contents,
            support: None,
        }
    }

    pub fn single_executable_without_support(executable: AnalysisArtifact) -> Self {
        Self::singleton_executable(AnalysisValue::artifact(executable))
    }

    fn singleton_executable(executable: AnalysisValue) -> Self {
        let files = AnalysisDepset::new(DepsetOrder::Default, vec![executable], Vec::new())
            .expect("a singleton executable artifact depset is valid");
        Self {
            contents: FilesToRunContents::SingletonExecutable(files),
            support: None,
        }
    }

    pub(crate) fn publication_eq_with(&self, other: &Self, state: &mut PublicationEqState) -> bool {
        self.parts().publication_eq_with(other.parts(), state)
    }

    fn parts(&self) -> FilesToRunParts<'_> {
        FilesToRunParts {
            files: self.files(),
            executable: self.executable(),
            support: self.support.as_deref(),
        }
    }

    fn with_support(
        &self,
        files_to_build: AnalysisDepset,
        support: Arc<RunfilesSupport>,
    ) -> Result<Self, ProviderError> {
        let Some(executable) = self.executable() else {
            return Err(ProviderError::MissingExecutable);
        };
        if self.support.is_some() {
            return Err(ProviderError::FilesToRunAlreadyComplete);
        }
        if !support.runfiles.files.to_list().iter().any(|value| {
            matches!(
                value.kind(),
                crate::analysis_value::AnalysisValueKind::Artifact(artifact)
                    if artifact == executable
            )
        }) {
            return Err(ProviderError::RunfilesMissingExecutable);
        }
        let runfiles_trees = AnalysisDepset::new(
            DepsetOrder::Default,
            vec![AnalysisValue::artifact(support.tree.clone())],
            Vec::new(),
        )
        .expect("a singleton runfiles-tree Artifact depset is valid");
        let files = AnalysisDepset::new(
            DepsetOrder::Default,
            vec![AnalysisValue::artifact(executable.clone())],
            vec![files_to_build, runfiles_trees],
        )
        .expect("typed files, runfiles tree, and executable compose in stable order");
        Ok(Self {
            contents: FilesToRunContents::explicit(files, executable.clone()),
            support: Some(support),
        })
    }
}

impl FilesToRunContents {
    fn explicit(files: AnalysisDepset, executable: AnalysisArtifact) -> Self {
        Self::Explicit(Arc::new(FilesToRunDetails { files, executable }))
    }
}

#[derive(Debug, Clone, Allocative)]
pub struct DefaultInfo {
    files_to_run: FilesToRunProvider,
    // The file view already owns the default files and executable.
    details: Option<Arc<DefaultInfoDetails>>,
}

#[derive(Debug, Allocative)]
pub(crate) struct DefaultInfoDetails {
    files: AnalysisDepset,
    default_runfiles: RetainedRunfiles,
    data_runfiles: RetainedRunfiles,
}

impl DefaultInfo {
    /// Complete native DefaultInfo with canonical empty runfiles, no executable,
    /// and the same File root in both DefaultInfo and FilesToRun.
    #[doc(hidden)]
    pub fn receipt_files_only(&self) -> Option<&AnalysisDepset> {
        match (
            &self.details,
            &self.files_to_run.contents,
            &self.files_to_run.support,
        ) {
            (None, FilesToRunContents::Files(files), None) => Some(files),
            _ => None,
        }
    }

    pub(crate) fn shares_file_view(&self, files: &FilesToRunProvider) -> bool {
        self.details.is_none() && self.files_to_run.shares_file_view(files)
    }

    pub(crate) fn from_file_view(files: &FilesToRunProvider) -> Self {
        Self {
            files_to_run: files.clone(),
            details: None,
        }
    }

    pub(crate) fn from_singleton_file(files: &AnalysisDepset) -> Option<Self> {
        FilesToRunParts::singleton(files)?;
        Some(Self {
            files_to_run: FilesToRunProvider {
                contents: FilesToRunContents::SingletonExecutable(files.clone()),
                support: None,
            },
            details: None,
        })
    }

    pub fn empty() -> Self {
        Self {
            files_to_run: FilesToRunProvider::empty(),
            details: None,
        }
    }

    pub fn from_files(files: AnalysisDepset) -> Result<Self, ProviderError> {
        Self::ensure_artifact_files(&files)?;
        Ok(Self {
            files_to_run: FilesToRunProvider::from_files(files),
            details: None,
        })
    }

    pub fn from_file_target(artifact: AnalysisArtifact) -> Self {
        Self {
            files_to_run: FilesToRunProvider::single_executable_without_support(artifact),
            details: None,
        }
    }

    pub fn from_source_file_target(
        label: slug_identity_v2::CanonicalLabel,
        ordinals: Option<&crate::SourceArtifactOrdinals>,
    ) -> Self {
        Self {
            files_to_run: FilesToRunProvider::singleton_executable(
                AnalysisValue::native_source_artifact(label, ordinals),
            ),
            details: None,
        }
    }

    pub fn files(&self) -> &AnalysisDepset {
        match &self.details {
            Some(details) => &details.files,
            None => self.files_to_run.files(),
        }
    }

    pub fn default_runfiles(&self) -> &RetainedRunfiles {
        match &self.details {
            Some(details) => &details.default_runfiles,
            None => RetainedRunfiles::canonical_empty(),
        }
    }

    pub fn data_runfiles(&self) -> &RetainedRunfiles {
        match &self.details {
            Some(details) => &details.data_runfiles,
            None => RetainedRunfiles::canonical_empty(),
        }
    }

    pub fn executable(&self) -> Option<&AnalysisArtifact> {
        self.files_to_run.executable()
    }

    pub fn files_to_run(&self) -> &FilesToRunProvider {
        &self.files_to_run
    }

    pub fn into_files_to_run(self) -> FilesToRunProvider {
        self.files_to_run
    }

    pub(crate) fn has_details(&self) -> bool {
        self.details.is_some()
    }

    pub(crate) fn details_owner(&self) -> Option<&Arc<DefaultInfoDetails>> {
        self.details.as_ref()
    }

    pub fn with_runfiles_support(
        &self,
        support: Arc<RunfilesSupport>,
    ) -> Result<Self, ProviderError> {
        let files_to_run = self
            .files_to_run
            .with_support(self.files().clone(), support)?;
        let details = self.details.clone().unwrap_or_else(|| {
            Arc::new(DefaultInfoDetails {
                files: self.files().clone(),
                default_runfiles: RetainedRunfiles::empty(),
                data_runfiles: RetainedRunfiles::empty(),
            })
        });
        Ok(Self {
            files_to_run,
            details: Some(details),
        })
    }

    pub fn file_artifacts(&self) -> Vec<AnalysisArtifact> {
        self.files()
            .to_list()
            .into_iter()
            .map(|value| match value.kind() {
                crate::analysis_value::AnalysisValueKind::Artifact(artifact) => artifact.clone(),
                _ => unreachable!("DefaultInfo checked constructors retain only Files"),
            })
            .collect()
    }

    /// Creates the bounded analysis representation of an executable
    /// `DefaultInfo`. Explicit files retain the rule's declared file set;
    /// otherwise the executable is its sole default file and runfile.
    pub fn from_executable(
        executable_artifact: AnalysisArtifact,
        files: Option<AnalysisDepset>,
    ) -> Result<Self, ProviderError> {
        if let Some(files) = &files {
            Self::ensure_artifact_files(files)?;
        }
        let executable_files = AnalysisDepset::new(
            DepsetOrder::Default,
            vec![AnalysisValue::artifact(executable_artifact.clone())],
            Vec::new(),
        )
        .expect("a singleton executable artifact depset is valid");
        let effective_files = files.unwrap_or_else(|| executable_files.clone());
        let files_to_run = if effective_files == executable_files {
            executable_files
        } else {
            AnalysisDepset::new(
                DepsetOrder::Default,
                vec![AnalysisValue::artifact(executable_artifact.clone())],
                vec![effective_files.clone()],
            )
            .expect("typed DefaultInfo files compose with its executable")
        };
        let runfiles = RetainedRunfiles::empty()
            .with_artifact(executable_artifact.clone())
            .expect("an executable is a valid runfiles Artifact");
        Ok(Self {
            files_to_run: FilesToRunProvider::executable_without_support(
                files_to_run,
                executable_artifact,
            ),
            details: Some(Arc::new(DefaultInfoDetails {
                files: effective_files,
                default_runfiles: runfiles.clone(),
                data_runfiles: runfiles,
            })),
        })
    }

    pub fn from_effective(
        files: AnalysisDepset,
        default_runfiles: RetainedRunfiles,
        data_runfiles: RetainedRunfiles,
        executable: Option<AnalysisArtifact>,
    ) -> Result<Self, ProviderError> {
        Self::ensure_artifact_files(&files)?;
        let files_to_run = match &executable {
            Some(executable) => {
                let files_to_run = AnalysisDepset::new(
                    DepsetOrder::Default,
                    vec![AnalysisValue::artifact(executable.clone())],
                    vec![files.clone()],
                )
                .expect("typed DefaultInfo files compose with its executable");
                FilesToRunProvider::executable_without_support(files_to_run, executable.clone())
            }
            None => FilesToRunProvider::from_files(files.clone()),
        };
        let details = (!(files.shares_node_with(files_to_run.files())
            && default_runfiles.shares_canonical_empty()
            && data_runfiles.shares_canonical_empty()))
        .then(|| {
            Arc::new(DefaultInfoDetails {
                files,
                default_runfiles,
                data_runfiles,
            })
        });
        Ok(Self {
            files_to_run,
            details,
        })
    }

    fn ensure_artifact_files(files: &AnalysisDepset) -> Result<(), ProviderError> {
        match files.element_type() {
            AnalysisValueType::Empty => return Ok(()),
            AnalysisValueType::Artifact => {}
            element_type => {
                return Err(ProviderError::InvalidDefaultInfoFiles { element_type });
            }
        }
        for value in files.to_list() {
            if let crate::analysis_value::AnalysisValueKind::Artifact(AnalysisArtifact::Derived {
                output,
                ..
            }) = value.kind()
                && !matches!(
                    output.kind(),
                    ActionOutputKind::File | ActionOutputKind::Directory
                )
            {
                return Err(ProviderError::InvalidDefaultInfoArtifactKind {
                    kind: output.kind(),
                });
            }
        }
        Ok(())
    }

    fn publication_eq_with(&self, other: &Self, state: &mut PublicationEqState) -> bool {
        self.publication_parts()
            .publication_eq_with(other.publication_parts(), state)
    }

    pub(crate) fn publication_parts(&self) -> DefaultInfoParts<'_> {
        DefaultInfoParts {
            files: self.files(),
            default_runfiles: self.default_runfiles(),
            data_runfiles: self.data_runfiles(),
            executable: self.executable(),
            files_to_run: self.files_to_run().parts(),
        }
    }
}

impl PartialEq for DefaultInfo {
    fn eq(&self, other: &Self) -> bool {
        self.publication_parts() == other.publication_parts()
    }
}

impl Eq for DefaultInfo {}

#[derive(PartialEq, Eq)]
pub(crate) struct DefaultInfoParts<'a> {
    files: &'a AnalysisDepset,
    default_runfiles: &'a RetainedRunfiles,
    data_runfiles: &'a RetainedRunfiles,
    executable: Option<&'a AnalysisArtifact>,
    files_to_run: FilesToRunParts<'a>,
}

#[derive(PartialEq, Eq)]
struct FilesToRunParts<'a> {
    files: &'a AnalysisDepset,
    executable: Option<&'a AnalysisArtifact>,
    support: Option<&'a RunfilesSupport>,
}

impl<'a> FilesToRunParts<'a> {
    fn singleton(files: &'a AnalysisDepset) -> Option<Self> {
        let AnalysisValueKind::Artifact(executable) = files.singleton_value()?.kind() else {
            return None;
        };
        Some(Self {
            files,
            executable: Some(executable),
            support: None,
        })
    }

    fn publication_eq_with(&self, other: Self, state: &mut PublicationEqState) -> bool {
        self.files.publication_eq_with(other.files, state)
            && self.executable == other.executable
            && match (self.support, other.support) {
                (Some(left), Some(right)) => left.publication_eq_with(right, state),
                (None, None) => true,
                _ => false,
            }
    }
}

impl<'a> DefaultInfoParts<'a> {
    pub(crate) fn from_file_view(files: &'a FilesToRunProvider) -> Self {
        Self::from_file_parts(files.parts())
    }

    pub(crate) fn from_singleton_file(files: &'a AnalysisDepset) -> Option<Self> {
        Some(Self::from_file_parts(FilesToRunParts::singleton(files)?))
    }

    fn from_file_parts(files: FilesToRunParts<'a>) -> Self {
        let empty = RetainedRunfiles::canonical_empty();
        Self {
            files: files.files,
            default_runfiles: empty,
            data_runfiles: empty,
            executable: files.executable,
            files_to_run: files,
        }
    }

    pub(crate) fn publication_eq_with(&self, other: Self, state: &mut PublicationEqState) -> bool {
        self.files.publication_eq_with(other.files, state)
            && self
                .default_runfiles
                .publication_eq_with(other.default_runfiles, state)
            && self
                .data_runfiles
                .publication_eq_with(other.data_runfiles, state)
            && self.executable == other.executable
            && self
                .files_to_run
                .publication_eq_with(other.files_to_run, state)
    }
}

#[derive(Debug, Clone, Eq, PartialEq, Allocative)]
pub struct PlatformInfo {
    pub label: String,
    pub constraints: BTreeMap<String, String>,
    pub exec_properties: BTreeMap<String, String>,
}

impl PlatformInfo {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            constraints: BTreeMap::new(),
            exec_properties: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Eq, PartialEq, Allocative)]
pub enum ProviderValue {
    ConstraintValueInfo(crate::ConstraintValueInfo),
    TemplateVariableInfo(crate::TemplateVariableInfo),
    PackageSpecificationInfo(crate::PackageSpecificationInfo),
    DefaultInfo(DefaultInfo),
    OutputGroupInfo(OutputGroupInfo),
    RunEnvironmentInfo(RunEnvironmentInfo),
    FilesToRunProvider(FilesToRunProvider),
    PlatformInfo(PlatformInfo),
    Occurrence(ProviderOccurrence),
    FeatureFlagInfo(crate::FeatureFlagInfo),
}

impl ProviderValue {
    pub fn name(&self) -> ProviderName {
        match self {
            Self::ConstraintValueInfo(_) => ProviderName("ConstraintValueInfo".into()),
            Self::FeatureFlagInfo(_) => ProviderName("FeatureFlagInfo".into()),
            Self::TemplateVariableInfo(_) => ProviderName("TemplateVariableInfo".into()),
            Self::PackageSpecificationInfo(_) => ProviderName("PackageSpecificationInfo".into()),
            Self::DefaultInfo(_) => ProviderName("DefaultInfo".into()),
            Self::OutputGroupInfo(_) => ProviderName("OutputGroupInfo".into()),
            Self::RunEnvironmentInfo(_) => ProviderName("RunEnvironmentInfo".into()),
            Self::FilesToRunProvider(_) => ProviderName("FilesToRunProvider".into()),
            Self::PlatformInfo(_) => ProviderName("PlatformInfo".into()),
            Self::Occurrence(provider) => ProviderName(provider.identity().name().into()),
        }
    }

    pub(crate) fn identity(&self) -> ProviderIdentity {
        match self {
            Self::ConstraintValueInfo(_) => ProviderIdentity::builtin("ConstraintValueInfo"),
            Self::FeatureFlagInfo(_) => ProviderIdentity::builtin("FeatureFlagInfo"),
            Self::TemplateVariableInfo(_) => ProviderIdentity::builtin("TemplateVariableInfo"),
            Self::PackageSpecificationInfo(_) => {
                ProviderIdentity::builtin("PackageSpecificationInfo")
            }
            Self::DefaultInfo(_) => ProviderIdentity::builtin("DefaultInfo"),
            Self::OutputGroupInfo(_) => ProviderIdentity::builtin("OutputGroupInfo"),
            Self::RunEnvironmentInfo(_) => ProviderIdentity::builtin("RunEnvironmentInfo"),
            Self::FilesToRunProvider(_) => ProviderIdentity::builtin("FilesToRunProvider"),
            Self::PlatformInfo(_) => ProviderIdentity::builtin("PlatformInfo"),
            Self::Occurrence(provider) => provider.identity().clone(),
        }
    }

    pub(crate) fn publication_eq_with(&self, other: &Self, state: &mut PublicationEqState) -> bool {
        match (self, other) {
            (Self::ConstraintValueInfo(left), Self::ConstraintValueInfo(right)) => left == right,
            (Self::FeatureFlagInfo(left), Self::FeatureFlagInfo(right)) => {
                left.publication_eq(right)
            }
            (Self::TemplateVariableInfo(left), Self::TemplateVariableInfo(right)) => {
                left.publication_eq_with(right, state)
            }
            (Self::PackageSpecificationInfo(left), Self::PackageSpecificationInfo(right)) => {
                left == right
            }
            (Self::DefaultInfo(left), Self::DefaultInfo(right)) => {
                left.publication_eq_with(right, state)
            }
            (Self::OutputGroupInfo(left), Self::OutputGroupInfo(right)) => {
                left.publication_eq_with(right, state)
            }
            (Self::RunEnvironmentInfo(left), Self::RunEnvironmentInfo(right)) => left == right,
            (Self::FilesToRunProvider(left), Self::FilesToRunProvider(right)) => {
                left.publication_eq_with(right, state)
            }
            (Self::PlatformInfo(left), Self::PlatformInfo(right)) => left == right,
            (Self::Occurrence(left), Self::Occurrence(right)) => {
                left.publication_eq_with(right, state)
            }
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Dupe, Allocative)]
pub struct ProviderCollection(Arc<ProviderCollectionData>);

#[derive(Debug, Allocative)]
struct ProviderCollectionData {
    providers: SmallMap<ProviderIdentity, ProviderValue>,
}

impl ProviderCollection {
    pub(crate) fn storage_identity(&self) -> usize {
        Arc::as_ptr(&self.0) as usize
    }

    /// Exact retained provider collection used by the configured dependency view.
    #[doc(hidden)]
    pub fn shares_exact_backing(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    pub(crate) fn owner_projection_backing_bytes(&self) -> Option<usize> {
        // The containing native audit charges every inline ProviderValue.
        let inline = self
            .len()
            .checked_mul(std::mem::size_of::<ProviderValue>())?;
        self.0
            .providers
            .retained_storage_bytes_upper_bound()?
            .checked_sub(inline)?
            .checked_add(
                std::mem::size_of::<ProviderCollectionData>() + 2 * std::mem::size_of::<usize>(),
            )
    }

    pub fn len(&self) -> usize {
        self.0.providers.len()
    }

    pub fn new(values: Vec<ProviderValue>) -> Result<Self, ProviderError> {
        Self::from_values(values, true)
    }

    pub fn from_values(
        values: Vec<ProviderValue>,
        require_default_info: bool,
    ) -> Result<Self, ProviderError> {
        let mut providers = SmallMap::with_capacity(values.len());
        for value in values {
            if let ProviderValue::Occurrence(occurrence) = &value {
                if occurrence.identity().is_builtin("FeatureFlagInfo") {
                    return Err(ProviderError::InvalidFeatureFlagInfoOccurrence);
                }
                if occurrence.identity().is_builtin("ConstraintValueInfo") {
                    return Err(ProviderError::InvalidConstraintValueInfoOccurrence);
                }
            }

            match providers.entry(value.identity()) {
                starlark_map::small_map::Entry::Vacant(slot) => {
                    slot.insert(value);
                }
                starlark_map::small_map::Entry::Occupied(_) => {
                    return Err(ProviderError::DuplicateProvider { name: value.name() });
                }
            }
        }
        if require_default_info
            && !providers.contains_key(&ProviderIdentity::builtin("DefaultInfo"))
        {
            return Err(ProviderError::MissingDefaultInfo);
        }
        Ok(Self(Arc::new(ProviderCollectionData { providers })))
    }

    pub fn contains(&self, identity: &ProviderIdentity) -> bool {
        self.0.providers.contains_key(identity)
    }

    pub fn get(&self, identity: &ProviderIdentity) -> Option<&ProviderValue> {
        self.0.providers.get(identity)
    }

    /// Borrow the exact insertion-order provider coordinate of this immutable
    /// collection. A saved receipt slot is valid only in the original owner.
    #[doc(hidden)]
    pub fn get_index(&self, slot: usize) -> Option<(&ProviderIdentity, &ProviderValue)> {
        self.0.providers.get_index(slot)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&ProviderIdentity, &ProviderValue)> {
        self.0.providers.iter()
    }

    /// Borrow the canonical hashes of the unique, ordered provider identities.
    pub fn iter_hashed(
        &self,
    ) -> impl Iterator<Item = (starlark_map::Hashed<&ProviderIdentity>, &ProviderValue)> {
        self.0.providers.iter_hashed()
    }

    pub fn names(&self) -> impl Iterator<Item = ProviderName> + '_ {
        self.0.providers.values().map(ProviderValue::name)
    }

    pub fn occurrences(&self) -> impl Iterator<Item = &ProviderOccurrence> {
        self.0.providers.values().filter_map(|value| match value {
            ProviderValue::Occurrence(occurrence) => Some(occurrence),
            _ => None,
        })
    }

    pub fn user(&self, id: &ProviderId) -> Option<&ProviderOccurrence> {
        match self.0.providers.get(&ProviderIdentity::user(id.dupe())) {
            Some(ProviderValue::Occurrence(provider)) => Some(provider),
            _ => None,
        }
    }

    pub fn default_info(&self) -> Option<&DefaultInfo> {
        match self
            .0
            .providers
            .get(&ProviderIdentity::builtin("DefaultInfo"))
        {
            Some(ProviderValue::DefaultInfo(info)) => Some(info),
            _ => None,
        }
    }

    pub fn package_specification_info(&self) -> Option<&crate::PackageSpecificationInfo> {
        match self.get(&ProviderIdentity::builtin("PackageSpecificationInfo")) {
            Some(ProviderValue::PackageSpecificationInfo(info)) => Some(info),
            _ => None,
        }
    }

    pub fn run_environment_info(&self) -> Option<&RunEnvironmentInfo> {
        match self.get(&ProviderIdentity::builtin("RunEnvironmentInfo")) {
            Some(ProviderValue::RunEnvironmentInfo(info)) => Some(info),
            _ => None,
        }
    }

    pub fn template_variable_info(&self) -> Option<&crate::TemplateVariableInfo> {
        match self.get(&ProviderIdentity::builtin("TemplateVariableInfo")) {
            Some(ProviderValue::TemplateVariableInfo(info)) => Some(info),
            _ => None,
        }
    }

    pub fn feature_flag_info(&self) -> Option<&crate::FeatureFlagInfo> {
        match self.get(&ProviderIdentity::builtin("FeatureFlagInfo")) {
            Some(ProviderValue::FeatureFlagInfo(info)) => Some(info),
            _ => None,
        }
    }

    pub fn with_default_info(&self, info: DefaultInfo) -> Self {
        let mut providers = self.0.providers.clone();
        let previous = providers.insert(
            ProviderIdentity::builtin("DefaultInfo"),
            ProviderValue::DefaultInfo(info),
        );
        debug_assert!(matches!(previous, Some(ProviderValue::DefaultInfo(_))));
        Self(Arc::new(ProviderCollectionData { providers }))
    }

    pub fn output_group_info(&self) -> Option<&OutputGroupInfo> {
        match self.get(&ProviderIdentity::builtin("OutputGroupInfo")) {
            Some(ProviderValue::OutputGroupInfo(info)) => Some(info),
            _ => None,
        }
    }

    /// Builtin-only lookup: user providers named `ToolchainInfo` never match.
    pub fn toolchain_info(&self) -> Option<&ProviderOccurrence> {
        match self
            .0
            .providers
            .get(&ProviderIdentity::builtin("ToolchainInfo"))
        {
            Some(ProviderValue::Occurrence(info)) => Some(info),
            _ => None,
        }
    }

    pub(crate) fn publication_eq_with(&self, other: &Self, state: &mut PublicationEqState) -> bool {
        self.0.providers.len() == other.0.providers.len()
            && self.0.providers.iter().all(|(identity, value)| {
                other
                    .0
                    .providers
                    .get(identity)
                    .is_some_and(|other| value.publication_eq_with(other, state))
            })
    }
}

impl PartialEq for ProviderCollection {
    fn eq(&self, other: &Self) -> bool {
        self.publication_eq_with(other, &mut PublicationEqState::default())
    }
}

impl Eq for ProviderCollection {}

/// The provider inputs retained by a configured function owner for comparison.
#[doc(hidden)]
#[derive(Debug, Clone, Allocative)]
pub struct OwnerDependencyProviderWitnesses(OwnerProviderWitnesses);

#[derive(Debug, Clone, Allocative)]
enum OwnerProviderWitnesses {
    Native(ProviderCollection),
    Mixed(Arc<SmallMap<ProviderIdentity, OwnerProviderWitness>>),
}

#[derive(Debug, Allocative)]
pub(crate) enum OwnerProviderWitness {
    Projected(crate::PublishedValueRef),
    Platform(OwnerPlatformWitness),
    Native(ProviderValue),
}

#[derive(Debug, Allocative, Eq, PartialEq)]
pub(crate) struct OwnerPlatformWitness {
    label: Box<str>,
    constraints: Box<[(Box<str>, Box<str>)]>,
    exec_properties: Box<[(Box<str>, Box<str>)]>,
}

impl OwnerPlatformWitness {
    fn from_platform(platform: &PlatformInfo) -> Self {
        let rows = |map: &BTreeMap<String, String>| {
            let mut rows = Vec::with_capacity(map.len());
            rows.extend(
                map.iter()
                    .map(|(key, value)| (Box::from(key.as_str()), Box::from(value.as_str()))),
            );
            rows.into_boxed_slice()
        };
        Self {
            label: Box::from(platform.label.as_str()),
            constraints: rows(&platform.constraints),
            exec_properties: rows(&platform.exec_properties),
        }
    }
}

impl OwnerProviderWitness {
    pub(crate) fn origin(value: &ProviderValue) -> Option<&crate::PublishedValueRef> {
        match value {
            ProviderValue::Occurrence(provider) => provider.original_origin(),
            _ => None,
        }
    }

    pub(crate) fn from_value(value: &ProviderValue) -> Self {
        if let ProviderValue::PlatformInfo(platform) = value {
            return Self::Platform(OwnerPlatformWitness::from_platform(platform));
        }
        match Self::origin(value) {
            Some(origin) => Self::Projected(origin.clone()),
            None => Self::Native(value.clone()),
        }
    }

    fn publication_eq_with(&self, other: &Self, state: &mut PublicationEqState) -> bool {
        match (self, other) {
            (Self::Projected(left), Self::Projected(right)) => {
                left.publication_eq_with(right, state)
            }
            (Self::Native(left), Self::Native(right)) => left.publication_eq_with(right, state),
            (Self::Platform(left), Self::Platform(right)) => left == right,
            _ => false,
        }
    }
}

impl OwnerDependencyProviderWitnesses {
    /// Whether the retained equality representation contains original provider rows.
    #[doc(hidden)]
    pub fn requires_original_witness(&self) -> bool {
        matches!(&self.0, OwnerProviderWitnesses::Mixed(_))
    }

    /// Borrow the native builtin DefaultInfo.default_runfiles.files input.
    #[doc(hidden)]
    pub fn default_runfiles_files_for_witness(&self) -> Option<&AnalysisDepset> {
        let info = match &self.0 {
            OwnerProviderWitnesses::Native(providers) => providers.default_info()?,
            OwnerProviderWitnesses::Mixed(providers) => {
                let OwnerProviderWitness::Native(ProviderValue::DefaultInfo(info)) =
                    providers.get(&ProviderIdentity::builtin("DefaultInfo"))?
                else {
                    return None;
                };
                info
            }
        };
        Some(&info.default_runfiles().files)
    }

    pub(crate) fn native_for_witness(&self) -> Option<&ProviderCollection> {
        match &self.0 {
            OwnerProviderWitnesses::Native(providers) => Some(providers),
            OwnerProviderWitnesses::Mixed(_) => None,
        }
    }

    pub(crate) fn mixed_for_witness(
        &self,
    ) -> Option<&SmallMap<ProviderIdentity, OwnerProviderWitness>> {
        match &self.0 {
            OwnerProviderWitnesses::Native(_) => None,
            OwnerProviderWitnesses::Mixed(providers) => Some(providers),
        }
    }

    pub(crate) fn native(providers: ProviderCollection) -> Self {
        Self(OwnerProviderWitnesses::Native(providers))
    }

    pub(crate) fn mixed(providers: SmallMap<ProviderIdentity, OwnerProviderWitness>) -> Self {
        Self(OwnerProviderWitnesses::Mixed(Arc::new(providers)))
    }

    pub(crate) fn publication_eq_with(&self, other: &Self, state: &mut PublicationEqState) -> bool {
        match (&self.0, &other.0) {
            (OwnerProviderWitnesses::Native(left), OwnerProviderWitnesses::Native(right)) => {
                left.publication_eq_with(right, state)
            }
            (OwnerProviderWitnesses::Mixed(left), OwnerProviderWitnesses::Mixed(right)) => {
                left.len() == right.len()
                    && left.iter_hashed().all(|(key, value)| {
                        right
                            .get_hashed(key)
                            .is_some_and(|other| value.publication_eq_with(other, state))
                    })
            }
            _ => false,
        }
    }
}
