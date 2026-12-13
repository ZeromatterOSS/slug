//! Source identity separates observed host files from bundled private catalogs.
use std::borrow::Cow;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

use allocative::Allocative;
use compact_str::CompactString;
use slug_identity_v2::CanonicalLabel;
use slug_identity_v2::CanonicalRepoName;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
pub enum ModuleSourceOrigin {
    /// Existing source observers own normalization and filesystem admission.
    Workspace(PathBuf),
    Builtin(BuiltinSourceOrigin),
    BuiltinRepository(Arc<BuiltinRepositorySourceOrigin>),
    RegistryArchive(Arc<RepositoryFileSourceOrigin>),
    GeneratedRepositoryFile(Arc<RepositoryFileSourceOrigin>),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
pub struct BuiltinSourceOrigin {
    catalog: CompactString,
    path: CompactString,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
pub struct BuiltinRepositorySourceOrigin {
    source: BuiltinSourceOrigin,
    filename: CompactString,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
pub struct RepositoryFileSourceOrigin {
    repository: CanonicalRepoName,
    relative: Arc<PathBuf>,
    filename: CompactString,
}

pub type RegistryArchiveSourceOrigin = RepositoryFileSourceOrigin;

impl ModuleSourceOrigin {
    /// Loading validates the archive and its bytes before building this
    /// semantic coordinate. The coordinate grants no filesystem authority.
    pub fn registry_archive(
        repository: CanonicalRepoName,
        relative: Arc<PathBuf>,
    ) -> Result<Self, String> {
        Self::repository_file(repository, relative, "archive").map(Self::RegistryArchive)
    }

    /// Loading authenticates the exact authored File in the selected generation.
    /// This coordinate does not retain its operational path or instance.
    pub fn generated_repository_file(
        repository: CanonicalRepoName,
        relative: Arc<PathBuf>,
    ) -> Result<Self, String> {
        Self::repository_file(repository, relative, "generated").map(Self::GeneratedRepositoryFile)
    }

    fn repository_file(
        repository: CanonicalRepoName,
        relative: Arc<PathBuf>,
        kind: &str,
    ) -> Result<Arc<RepositoryFileSourceOrigin>, String> {
        let path = relative.as_os_str().as_encoded_bytes();
        if repository.is_root()
            || relative
                .components()
                .any(|component| !matches!(component, std::path::Component::Normal(_)))
            || path.contains(&0)
            || path
                .split(|byte| std::path::is_separator(char::from(*byte)))
                .any(|component| matches!(component, b"" | b"." | b".."))
        {
            return Err(format!(
                "{kind} module requires a canonical repository and exact relative source path"
            ));
        }
        #[cfg(unix)]
        let display_path: String = path.iter().copied().map(char::from).collect();
        #[cfg(not(unix))]
        let display_path = relative
            .to_str()
            .ok_or_else(|| format!("{kind} module source path encoding"))?;
        let filename = CompactString::new(format!("{repository}//{display_path}"));
        Ok(Arc::new(RepositoryFileSourceOrigin {
            repository,
            relative,
            filename,
        }))
    }

    pub fn archive_coordinate(&self) -> Option<(&CanonicalRepoName, &Path)> {
        match self {
            Self::RegistryArchive(archive) => {
                Some((&archive.repository, archive.relative.as_path()))
            }
            _ => None,
        }
    }

    /// Stable UTF-8 diagnostics for the archive domain.
    pub fn archive_filename(&self) -> Option<&str> {
        match self {
            Self::RegistryArchive(archive) => Some(archive.filename.as_str()),
            _ => None,
        }
    }

    pub fn generated_file_coordinate(&self) -> Option<(&CanonicalRepoName, &Path)> {
        match self {
            Self::GeneratedRepositoryFile(file) => {
                Some((&file.repository, file.relative.as_path()))
            }
            _ => None,
        }
    }

    /// The stable Starlark filename of an authenticated repository file.
    pub fn repository_filename(&self) -> Option<&str> {
        match self {
            Self::RegistryArchive(file) | Self::GeneratedRepositoryFile(file) => {
                Some(file.filename.as_str())
            }
            _ => None,
        }
    }

    /// This records a source domain, not authority to acquire or execute it.
    /// The loader must separately validate the complete catalog and its bytes.
    pub fn builtin(catalog: &str, path: &str) -> Result<Self, String> {
        if catalog.is_empty()
            || catalog.contains('\0')
            || path.is_empty()
            || !path.ends_with(".bzl")
            || path.contains(['\\', '\0'])
            || path.split('/').any(|part| matches!(part, "" | "." | ".."))
        {
            return Err(
                "builtin source requires a catalog and normalized relative .bzl path".into(),
            );
        }
        Ok(Self::Builtin(BuiltinSourceOrigin {
            catalog: catalog.into(),
            path: path.into(),
        }))
    }

    /// The loader must authenticate the catalog row before recording it.
    /// Its canonical label remains the Starlark filename.
    pub fn builtin_repository(
        catalog: &str,
        path: &str,
        label: &CanonicalLabel,
    ) -> Result<Self, String> {
        let package = label.package().package().as_str();
        let relative_target = if package.is_empty() {
            Some(path)
        } else {
            path.strip_prefix(package)
                .and_then(|tail| tail.strip_prefix('/'))
        };
        if label.package().repo().is_root() || relative_target != Some(label.target().as_str()) {
            return Err("builtin repository source coordinate mismatch".into());
        }
        let Self::Builtin(source) = Self::builtin(catalog, path)? else {
            unreachable!()
        };
        Ok(Self::BuiltinRepository(Arc::new(
            BuiltinRepositorySourceOrigin {
                source,
                filename: label.to_string().into(),
            },
        )))
    }

    pub fn builtin_repository_coordinate(&self) -> Option<(&str, &str, &str)> {
        let Self::BuiltinRepository(repository) = self else {
            return None;
        };
        Some((
            repository.source.catalog.as_str(),
            repository.source.path.as_str(),
            repository.filename.as_str(),
        ))
    }

    pub fn workspace_path(&self) -> Option<&Path> {
        match self {
            Self::Workspace(path) => Some(path),
            _ => None,
        }
    }

    pub fn builtin_catalog(&self) -> Option<&str> {
        match self {
            Self::Builtin(source) => Some(&source.catalog),
            Self::BuiltinRepository(source) => Some(&source.source.catalog),
            _ => None,
        }
    }

    pub fn catalog_relative_path(&self) -> Option<&str> {
        match self {
            Self::Builtin(source) => Some(&source.path),
            Self::BuiltinRepository(source) => Some(&source.source.path),
            _ => None,
        }
    }

    /// Presentation only. A relative builtin path never grants host I/O.
    pub fn diagnostic_path(&self) -> Cow<'_, Path> {
        Cow::Borrowed(match self {
            Self::Workspace(path) => path,
            Self::Builtin(source) => Path::new(source.path.as_str()),
            Self::BuiltinRepository(source) => Path::new(source.filename.as_str()),
            Self::RegistryArchive(source) | Self::GeneratedRepositoryFile(source) => {
                Path::new(source.filename.as_str())
            }
        })
    }

    /// Complete builtin text capacity, including the catalog namespace.
    /// Workspace paths retain their existing admitted path-length policy.
    /// Callers additionally forecast the complete inline enum/header storage.
    pub fn retained_text_bytes(&self) -> Option<usize> {
        match self {
            Self::Workspace(path) => Some(path.as_os_str().len()),
            Self::Builtin(source) => source
                .catalog
                .capacity()
                .checked_add(source.path.capacity()),
            Self::BuiltinRepository(source) => source
                .source
                .catalog
                .capacity()
                .checked_add(source.source.path.capacity())?
                .checked_add(source.filename.capacity())?
                .checked_add(
                    std::mem::size_of::<BuiltinRepositorySourceOrigin>()
                        + 2 * std::mem::size_of::<usize>(),
                ),
            Self::RegistryArchive(source) | Self::GeneratedRepositoryFile(source) => source
                .repository
                .retained_capacity_bytes()
                .checked_add(source.relative.capacity())?
                .checked_add(source.filename.capacity())?
                .checked_add(
                    std::mem::size_of::<PathBuf>()
                        + std::mem::size_of::<RepositoryFileSourceOrigin>()
                        + 4 * std::mem::size_of::<usize>(),
                ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_domains_and_catalogs_remain_structurally_distinct() {
        let builtin = ModuleSourceOrigin::builtin("bazel9.2", "common/value.bzl").unwrap();
        let restored = ModuleSourceOrigin::builtin("bazel9.2", "common/value.bzl").unwrap();
        assert_eq!(builtin, restored);
        assert_eq!(builtin.workspace_path(), None);
        assert_eq!(builtin.builtin_catalog(), Some("bazel9.2"));
        assert_eq!(builtin.catalog_relative_path(), Some("common/value.bzl"));
        assert_eq!(
            builtin.diagnostic_path().as_ref(),
            Path::new("common/value.bzl")
        );
        let ModuleSourceOrigin::Builtin(payload) = &builtin else {
            unreachable!()
        };
        assert_eq!(
            builtin.retained_text_bytes(),
            Some(payload.catalog.capacity() + payload.path.capacity())
        );
        assert_ne!(
            builtin,
            ModuleSourceOrigin::Workspace("common/value.bzl".into())
        );
        assert_ne!(
            builtin,
            ModuleSourceOrigin::builtin("other", "common/value.bzl").unwrap()
        );
        assert_ne!(
            builtin,
            ModuleSourceOrigin::builtin("bazel9.2", "common/other.bzl").unwrap()
        );
    }

    #[test]
    fn builtin_paths_cannot_acquire_workspace_path_authority() {
        for path in [
            "",
            "/absolute.bzl",
            "../file.bzl",
            "a/../file.bzl",
            "./file.bzl",
            "a//file.bzl",
            "a\\file.bzl",
            "file.bzl\0",
            "file.txt",
        ] {
            assert!(
                ModuleSourceOrigin::builtin("catalog", path).is_err(),
                "{path:?}"
            );
        }
        assert!(ModuleSourceOrigin::builtin("", "file.bzl").is_err());
        assert!(ModuleSourceOrigin::builtin("bad\0catalog", "file.bzl").is_err());
        let workspace = ModuleSourceOrigin::Workspace("/actual/source.bzl".into());
        assert_eq!(
            workspace.workspace_path(),
            Some(Path::new("/actual/source.bzl"))
        );
        assert_eq!(workspace.builtin_catalog(), None);
        assert_eq!(workspace.catalog_relative_path(), None);
        assert_eq!(
            workspace.retained_text_bytes(),
            Some("/actual/source.bzl".len())
        );
    }
}
