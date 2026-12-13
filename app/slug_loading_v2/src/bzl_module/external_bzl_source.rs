//! Preserve the source reader's logical path with its exact bytes and observations.
use super::*;

#[derive(Debug)]
pub(super) struct ExternalBzlSourceValue {
    pub(super) bytes: Arc<[u8]>,
    pub(super) source_name: String,
    pub(super) origin: slug_build_api_v2::ModuleSourceOrigin,
    pub(super) observations: PathObservationEpoch,
}

// Both request routes preserve the SAME native source reader contract. This
// never canonicalizes a path or reads the host; logical_path came with bytes.
fn present(
    bytes: Arc<[u8]>,
    logical_path: NormalizedAbsolutePath,
    label: CanonicalLabel,
    observations: PathObservationEpoch,
) -> Result<ExternalBzlSourceValue, ExternalBzlDriverOutcome> {
    match external_source_name(&logical_path) {
        Ok(source_name) => Ok(ExternalBzlSourceValue {
            bytes,
            source_name,
            origin: slug_build_api_v2::ModuleSourceOrigin::Workspace(
                logical_path.as_path().to_path_buf(),
            ),
            observations,
        }),
        Err(()) => Err(external_bzl_complete(
            Err(ExternalBzlModuleError::Encoding { label }),
            observations,
        )),
    }
}

pub(super) fn finish_external_bzl_source(
    child: ExternalBzlSourceChild,
    label: CanonicalLabel,
) -> Result<ExternalBzlSourceValue, ExternalBzlDriverOutcome> {
    match child {
        ExternalBzlSourceChild::Root(result, observations) => match result {
            Ok(HostRepositorySourceFileValue::Present {
                bytes,
                logical_path,
            }) => present(bytes, logical_path, label, observations),
            Ok(HostRepositorySourceFileValue::Absent) => Err(external_bzl_complete(
                Err(ExternalBzlModuleError::Absent { label }),
                observations,
            )),
            Err(error) => Err(external_bzl_complete(
                Err(ExternalBzlModuleError::Source { label, error }),
                observations,
            )),
        },
        ExternalBzlSourceChild::Observation(result, observations) => match result.as_ref() {
            Ok(HostRepositorySourceObservation::Builtin(value)) => {
                let origin = (label.package().repo().as_str() == "bazel_tools")
                    .then(|| {
                        slug_build_api_v2::ModuleSourceOrigin::builtin_repository(
                            value.catalog_tag(),
                            value.path(),
                            &label,
                        )
                    })
                    .and_then(Result::ok);
                let Some(origin) = origin else {
                    return Err(external_bzl_complete(
                        Err(ExternalBzlModuleError::SourceCompute {
                            label,
                            message: "builtin source coordinate mismatch".into(),
                        }),
                        observations,
                    ));
                };
                Ok(ExternalBzlSourceValue {
                    bytes: value.bytes_arc().dupe(),
                    source_name: label.to_string(),
                    origin,
                    observations,
                })
            }
            Ok(HostRepositorySourceObservation::Request(
                HostRepositorySourceFileValue::Present {
                    bytes,
                    logical_path,
                },
            )) => present(bytes.dupe(), logical_path.dupe(), label, observations),
            Ok(HostRepositorySourceObservation::Request(HostRepositorySourceFileValue::Absent)) => {
                Err(external_bzl_complete(
                    Err(ExternalBzlModuleError::Absent { label }),
                    observations,
                ))
            }
            Err(error) => Err(external_bzl_complete(
                Err(ExternalBzlModuleError::SourceObservation {
                    label,
                    error: error.clone(),
                }),
                observations,
            )),
        },
        ExternalBzlSourceChild::VerifiedArchive(bytes, coordinate, observations) => {
            let origin = (coordinate.repository() == label.package().repo())
                .then(|| {
                    slug_build_api_v2::ModuleSourceOrigin::registry_archive(
                        coordinate.repository().clone(),
                        coordinate.relative_path().dupe(),
                    )
                })
                .and_then(Result::ok);
            match origin {
                Some(origin) => Ok(ExternalBzlSourceValue {
                    bytes,
                    source_name: origin_starlark_source_name(&origin),
                    origin,
                    observations,
                }),
                None => Err(external_bzl_complete(
                    Err(ExternalBzlModuleError::SourceCompute {
                        label,
                        message: "verified archive source coordinate mismatch".into(),
                    }),
                    observations,
                )),
            }
        }
        ExternalBzlSourceChild::VerifiedGeneratedFile(bytes, coordinate, observations) => {
            let origin = (coordinate.repository() == label.package().repo())
                .then(|| {
                    slug_build_api_v2::ModuleSourceOrigin::generated_repository_file(
                        coordinate.repository().clone(),
                        coordinate.relative_path().dupe(),
                    )
                })
                .and_then(Result::ok);
            match origin {
                Some(origin) => Ok(ExternalBzlSourceValue {
                    bytes,
                    source_name: origin_starlark_source_name(&origin),
                    origin,
                    observations,
                }),
                None => Err(external_bzl_complete(
                    Err(ExternalBzlModuleError::SourceCompute {
                        label,
                        message: "verified generated source coordinate mismatch".into(),
                    }),
                    observations,
                )),
            }
        }
        ExternalBzlSourceChild::DependencyCycle(cycle) => Err(external_bzl_complete(
            Err(ExternalBzlModuleError::DependencyCycle(cycle)),
            PathObservationEpoch::empty(),
        )),
        ExternalBzlSourceChild::Compute(message) => Err(external_bzl_complete(
            Err(ExternalBzlModuleError::SourceCompute { label, message }),
            PathObservationEpoch::empty(),
        )),
    }
}

#[cfg(test)]
mod tests;
