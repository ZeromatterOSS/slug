//! Authenticate each selected reservation before granting its writer.
//! All observations must already be complete in the configured attempt.
use sha2::Digest;
use sha2::Sha256;
use slug_bzlmod_v2::BuiltinBazelToolsSnapshot;
use slug_bzlmod_v2::HostCanonicalRepositoryRoute;
use slug_bzlmod_v2::HostCanonicalSelectedModuleIdentity;
use slug_bzlmod_v2::HostCanonicalSelectedModuleKind;
use slug_bzlmod_v2::HostSelectedExtensionDefinitionSource;
use slug_bzlmod_v2::HostSelectedExtensionOwnerInputs;
use slug_bzlmod_v2::HostSelectedExtensionOwnerInputsObservationKey;
use slug_bzlmod_v2::HostSelectedExtensionOwnerKind;
use slug_bzlmod_v2::HostSelectedInnateRepositoryOwnerInputsObservationKey;
use slug_bzlmod_v2::NonrootAttributeValue;
use slug_bzlmod_v2::NonrootExtensionTag;
use slug_bzlmod_v2::RepoSpec;
use slug_bzlmod_v2::RepositoryMaterializationPathPolicy::VerifiedSelectedRegistryArchive;
use slug_bzlmod_v2::RepositoryMaterializationResult;
use slug_bzlmod_v2::RepositoryMaterializationSuccess;
use slug_bzlmod_v2::RepositoryPlatformKey;
use slug_bzlmod_v2::RepositoryWorkspaceReservationDemand;
use slug_bzlmod_v2::SourcePreparationNeeds;
use slug_bzlmod_v2::SourcePreparationOutcome;
use slug_identity_v2::ApparentRepoName;
use slug_identity_v2::CanonicalLabel;
use slug_loading_v2::HostCanonicalRepositoryRouteObservationKey;
use slug_loading_v2::HostSelectedExtensionOwnerCertificateObservationKey;
use slug_loading_v2::ObservedHostCanonicalRepositoryRoute;
use slug_workspace_v2::NormalizedAbsolutePath;
use slug_workspace_v2::PathObservationDemand;
use slug_workspace_v2::PathObservationEpoch;
use slug_workspace_v2::PathObservationNamespace;
use slug_workspace_v2::PathObservationOperation;
use slug_workspace_v2::PathObservationResult;
use slug_workspace_v2::PathOperationResult;

use super::NativeDemandCommand;
use super::NativeDemandSessionError;
use super::registry_profile::Profile;
use crate::runtime::dice::source_preparation::locked_query::APPLE_REPO;
use crate::runtime::dice::source_preparation::locked_query::CC_REPO;
use crate::runtime::dice::source_preparation::locked_query::HOST_REPO;
use crate::runtime::dice::source_preparation::locked_query::JAVA_PROXY_REPO;
use crate::runtime::dice::source_preparation::locked_query::JDK_REPO;
use crate::runtime::dice::source_preparation::locked_query::PYTHON_CONFIG_REPO;
use crate::runtime::dice::source_preparation::locked_query::RemoteJdk;
use crate::runtime::dice::source_preparation::locked_query::SHELL_REPO;
use crate::runtime::dice::source_preparation::locked_query::TOOLCHAINS_ORDINAL;
use crate::runtime::dice::source_preparation::locked_query::TOOLCHAINS_REPO;
use crate::runtime::dice::source_preparation::locked_query::WINSDK_REPO;
use crate::runtime::dice::source_preparation::locked_query::verify_apple_spec;
use crate::runtime::dice::source_preparation::locked_query::verify_cc_spec;
use crate::runtime::dice::source_preparation::locked_query::verify_host_spec;
use crate::runtime::dice::source_preparation::locked_query::verify_java_proxy_spec;
use crate::runtime::dice::source_preparation::locked_query::verify_jdk_spec;
use crate::runtime::dice::source_preparation::locked_query::verify_shell_spec;
use crate::runtime::dice::source_preparation::locked_query::verify_toolchains_spec;
use crate::runtime::dice::source_preparation::locked_query::verify_winsdk_spec;

#[path = "jdk_reservation.rs"]
mod jdk;
#[path = "kotlin_reservation.rs"]
mod kotlin;
#[path = "python_registration.rs"]
pub(super) mod python;
#[path = "python_config_reservation.rs"]
mod python_config;
#[path = "rust_tools.rs"]
mod rust_tools;
#[path = "swift_reservation.rs"]
pub(super) mod swift;

pub(super) const SWIFT_FILES: &[super::registry_read::BaseFile] = swift::DECLARATIONS;

const NAME: &str = "host_platform";
const TOOLCHAINS: &str = "rust_toolchains";
const WINSDK: &str = "local_config_winsdk";
const CC: &str = "local_config_cc_toolchains";
const COMPILER: &str = "local_config_cc";
const COMPILER_REPO: &str = "rules_cc++cc_configure_extension+local_config_cc";
const SHELL: &str = "local_config_shell";
const APPLE: &str = "local_config_apple_cc_toolchains";
const APPLE_COMPILER: &str = "local_config_apple_cc";
const APPLE_COMPILER_REPO: &str =
    "apple_support++apple_cc_configure_extension+local_config_apple_cc";
const JAVA_PROXY: &str = "compatibility_proxy";
const PYTHON_INTERNAL: &str = "rules_python_internal";

#[derive(Clone, Copy)]
enum Selection {
    Host,
    Toolchains,
    RustTools,
    Winsdk,
    Cc,
    Compiler,
    Shell,
    Apple,
    JavaProxy,
    LocalJdk,
    RemoteJdk(RemoteJdk),
    Kotlin,
    Swift,
    PythonConfig,
}

fn reservation(need: &SourcePreparationNeeds) -> Option<&RepositoryWorkspaceReservationDemand> {
    let reservations = need.workspace_reservations();
    let one = reservations.values().next()?;
    (reservations.len() == 1
        && *need == SourcePreparationNeeds::repository_workspace_reservation(one.clone()))
    .then_some(one.as_ref())
}

// Match the entire frontier, independent of owner iteration order. Do not
// hand a projection to the ordinary workspace driver.
pub(super) fn toolchain_pair(
    need: &SourcePreparationNeeds,
) -> Option<(
    &RepositoryWorkspaceReservationDemand,
    &RepositoryWorkspaceReservationDemand,
)> {
    let mut demands = need.workspace_reservations().values();
    let (a, b) = (demands.next()?, demands.next()?);
    let (tools, compiler) = match (a.key().repository().as_str(), b.key().repository().as_str()) {
        (rust_tools::REPO, COMPILER_REPO) => (a, b),
        (COMPILER_REPO, rust_tools::REPO) => (b, a),
        _ => return None,
    };
    let one = SourcePreparationNeeds::repository_workspace_reservation;
    (one(tools.clone()).try_union(&one(compiler.clone())).ok()? == *need)
        .then_some((tools, compiler))
}

pub(super) async fn verify_toolchain_pair(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    need: &SourcePreparationNeeds,
) -> Result<(), NativeDemandSessionError> {
    let (tools, compiler) =
        toolchain_pair(need).ok_or_else(|| super::refused("unexpected_toolchain_pair"))?;
    verify_demand(tx, command, Some(tools), Selection::RustTools).await?;
    verify_demand(tx, command, Some(compiler), Selection::Compiler).await?;
    eprintln!(
        "SLUG_LOCKED_TOOLCHAIN_PAIR rust_ordinal={} compiler_ordinal={} unused=true",
        tools.key().ordinal(),
        compiler.key().ordinal()
    );
    Ok(())
}

fn matches_route(
    route: &HostCanonicalRepositoryRoute,
    demand: &RepositoryWorkspaceReservationDemand,
    name: &str,
) -> bool {
    let key = demand.key();
    let view = route.view();
    view.workspace() == key.workspace()
        && view.canonical_repo() == key.repository()
        && view.mapping_context() == key.repository()
        && view.internal_name() == Some(name)
        && view.repo_spec() == Some(demand.repo_spec().as_ref())
        && view
            .generated_effect_seed()
            .is_some_and(|seed| seed.owner() == key.owner() && seed.ordinal() == key.ordinal())
        && route.mapping_target(&ApparentRepoName::new(name).unwrap()) == Some(key.repository())
}

pub(super) fn unused(
    command: &NativeDemandCommand<'_>,
    demand: &RepositoryWorkspaceReservationDemand,
) -> bool {
    let epoch = command.current_workspace_epoch();
    let repo = demand.key().repository();
    matches!(demand.find_in(epoch), Ok(None))
        && !epoch.transcripts().is_some_and(|rows| {
            rows.iter()
                .any(|row| row.reservation().repository() == repo)
        })
        && command
            .repository_results
            .entry_for_repository(repo)
            .is_none()
}

async fn unused_route(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    demand: &RepositoryWorkspaceReservationDemand,
) -> Result<ObservedHostCanonicalRepositoryRoute, &'static str> {
    if !unused(command, demand) {
        return Err("reused_reservation");
    }
    let key = demand.key();
    let route_key = HostCanonicalRepositoryRouteObservationKey::new(
        key.workspace().clone(),
        key.repository().clone(),
    );
    let Ok(SourcePreparationOutcome::Complete(Ok(observed))) = tx.compute(&route_key).await else {
        return Err("route_observation");
    };
    Ok(observed)
}

fn checked_route<'a>(
    observed: &'a ObservedHostCanonicalRepositoryRoute,
    demand: &RepositoryWorkspaceReservationDemand,
    name: &str,
) -> Result<&'a HostCanonicalRepositoryRoute, &'static str> {
    let route = observed.result().as_ref().as_ref().map_err(|_| "route")?;
    if !matches_route(route, demand, name) {
        return Err("changed_route");
    }
    Ok(route)
}

// platform_load has already checked this exact mixed frontier. Checking the
// generated route here grants no reservation or repository operation.
pub(super) async fn verify_python_slot(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    demand: &RepositoryWorkspaceReservationDemand,
) -> Result<(), NativeDemandSessionError> {
    let observed = unused_route(tx, command, demand)
        .await
        .map_err(super::refused)?;
    checked_route(&observed, demand, PYTHON_INTERNAL).map_err(super::refused)?;
    Ok(())
}

pub(super) async fn verify(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    need: &SourcePreparationNeeds,
) -> Result<(), NativeDemandSessionError> {
    verify_selected(tx, command, need, Selection::Host).await
}

pub(super) async fn verify_toolchains(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    need: &SourcePreparationNeeds,
) -> Result<(), NativeDemandSessionError> {
    verify_selected(tx, command, need, Selection::Toolchains).await
}

pub(super) async fn verify_winsdk(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    need: &SourcePreparationNeeds,
) -> Result<(), NativeDemandSessionError> {
    verify_selected(tx, command, need, Selection::Winsdk).await
}

pub(super) async fn verify_cc(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    need: &SourcePreparationNeeds,
) -> Result<(), NativeDemandSessionError> {
    verify_selected(tx, command, need, Selection::Cc).await
}

pub(super) async fn verify_shell(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    need: &SourcePreparationNeeds,
) -> Result<(), NativeDemandSessionError> {
    verify_selected(tx, command, need, Selection::Shell).await
}

pub(super) async fn verify_apple(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    need: &SourcePreparationNeeds,
) -> Result<(), NativeDemandSessionError> {
    verify_selected(tx, command, need, Selection::Apple).await
}

pub(super) async fn verify_java_proxy(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    need: &SourcePreparationNeeds,
) -> Result<(), NativeDemandSessionError> {
    verify_selected(tx, command, need, Selection::JavaProxy).await
}

pub(super) async fn verify_local_jdk(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    need: &SourcePreparationNeeds,
) -> Result<(), NativeDemandSessionError> {
    verify_selected(tx, command, need, Selection::LocalJdk).await
}

pub(super) async fn verify_remote_jdk(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    need: &SourcePreparationNeeds,
    config: RemoteJdk,
) -> Result<(), NativeDemandSessionError> {
    verify_selected(tx, command, need, Selection::RemoteJdk(config)).await
}

pub(super) async fn verify_kotlin(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    need: &SourcePreparationNeeds,
) -> Result<(), NativeDemandSessionError> {
    verify_selected(tx, command, need, Selection::Kotlin).await
}

pub(super) async fn verify_swift(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    need: &SourcePreparationNeeds,
) -> Result<(), NativeDemandSessionError> {
    verify_selected(tx, command, need, Selection::Swift).await
}

async fn verify_selected(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    need: &SourcePreparationNeeds,
    selection: Selection,
) -> Result<(), NativeDemandSessionError> {
    verify_demand(tx, command, reservation(need), selection).await
}

// The caller checks the whole mixed frontier and matches this demand to
// the preceding root's unused reservation before selecting the writer.
pub(super) async fn verify_python_config(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    demand: &RepositoryWorkspaceReservationDemand,
) -> Result<(), NativeDemandSessionError> {
    verify_demand(tx, command, Some(demand), Selection::PythonConfig).await
}

async fn verify_demand(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    demand: Option<&RepositoryWorkspaceReservationDemand>,
    selection: Selection,
) -> Result<(), NativeDemandSessionError> {
    let refused =
        |reason: &'static str| NativeDemandSessionError::SelectedExtensionCheckpointRefused {
            ordinal: 2,
            stage: match selection {
                Selection::Host => "locked_host_reservation",
                Selection::Toolchains => "locked_toolchains_reservation",
                Selection::RustTools => "locked_rust_tools_reservation",
                Selection::Winsdk => "locked_winsdk_reservation",
                Selection::Cc => "locked_cc_reservation",
                Selection::Compiler => "locked_compiler_reservation",
                Selection::Shell => "locked_shell_reservation",
                Selection::Apple => "locked_apple_reservation",
                Selection::JavaProxy => "locked_java_proxy_reservation",
                Selection::LocalJdk => "locked_local_jdk_reservation",
                Selection::RemoteJdk(_) => "locked_remote_jdk_reservation",
                Selection::Kotlin => "locked_kotlin_reservation",
                Selection::Swift => "locked_swift_reservation",
                Selection::PythonConfig => "locked_python_config_reservation",
            },
            reason: reason.into(),
        };
    let (repo, name, unique, ordinal) = match selection {
        Selection::Host => (HOST_REPO, NAME, "platforms+host_platform", 0),
        Selection::Toolchains => (
            TOOLCHAINS_REPO,
            TOOLCHAINS,
            "rules_rust++rust",
            TOOLCHAINS_ORDINAL,
        ),
        Selection::RustTools => (
            rust_tools::REPO,
            rust_tools::NAME,
            "rules_rust++rust",
            rust_tools::ORDINAL,
        ),
        Selection::Winsdk => (WINSDK_REPO, WINSDK, "bazel_tools+winsdk_configure", 0),
        Selection::Cc => (CC_REPO, CC, "rules_cc++cc_configure_extension", 0),
        Selection::Compiler => (
            COMPILER_REPO,
            COMPILER,
            "rules_cc++cc_configure_extension",
            1,
        ),
        Selection::Shell => (SHELL_REPO, SHELL, "rules_shell++sh_configure", 0),
        Selection::Apple => (
            APPLE_REPO,
            APPLE,
            "apple_support++apple_cc_configure_extension",
            0,
        ),
        Selection::JavaProxy => (
            JAVA_PROXY_REPO,
            JAVA_PROXY,
            "rules_java++compatibility_proxy",
            0,
        ),
        Selection::LocalJdk => (JDK_REPO, jdk::NAME, "rules_java++toolchains", jdk::ORDINAL),
        Selection::Kotlin => (kotlin::REPO, kotlin::NAME, kotlin::OWNER, 1),
        Selection::Swift => (swift::REPO, swift::NAME, swift::OWNER, 14),
        Selection::PythonConfig => (PYTHON_CONFIG_REPO, PYTHON_INTERNAL, python_config::OWNER, 0),
        Selection::RemoteJdk(config) => (
            config.repo,
            config.name,
            "rules_java++toolchains",
            config.ordinal,
        ),
    };
    let kind = match selection {
        Selection::Host
        | Selection::Toolchains
        | Selection::Cc
        | Selection::Compiler
        | Selection::RustTools
        | Selection::Shell
        | Selection::Apple
        | Selection::JavaProxy
        | Selection::LocalJdk
        | Selection::RemoteJdk(_)
        | Selection::Kotlin
        | Selection::PythonConfig
        | Selection::Swift => HostSelectedExtensionOwnerKind::ModuleExtension,
        Selection::Winsdk => HostSelectedExtensionOwnerKind::InnateRepositoryRule,
    };
    let demand = demand.ok_or_else(|| refused("expected_single_reservation"))?;
    let key = demand.key();
    if key.workspace() != command.runtime.repository_materializer.workspace()
        || key.repository().as_str() != repo
        || key.owner().kind() != kind
        || key.owner().unique_name().as_str() != unique
        || key.ordinal() != ordinal
    {
        return Err(refused("unexpected_reservation_slot"));
    }
    match selection {
        Selection::Host => verify_host_spec(demand.repo_spec()),
        Selection::Toolchains => verify_toolchains_spec(demand.repo_spec()),
        Selection::RustTools => rust_tools::verify_spec(demand.repo_spec()),
        Selection::Winsdk => verify_winsdk_spec(demand.repo_spec()),
        Selection::Cc => verify_cc_spec(demand.repo_spec()),
        Selection::Compiler
            if cc_sibling(
                CC,
                repo,
                demand.repo_spec(),
                name,
                &CanonicalLabel::parse("@@rules_cc+//cc/private/toolchain:cc_configure.bzl")
                    .unwrap(),
            ) =>
        {
            Ok(())
        }
        Selection::Compiler => Err("changed_cc_compiler"),
        Selection::Shell => verify_shell_spec(demand.repo_spec()),
        Selection::Apple => verify_apple_spec(demand.repo_spec()),
        Selection::JavaProxy => verify_java_proxy_spec(demand.repo_spec()),
        Selection::LocalJdk => verify_jdk_spec(demand.repo_spec()),
        Selection::Kotlin if kotlin::capabilities(demand.repo_spec()) => Ok(()),
        Selection::Kotlin => Err("unexpected_capabilities_request"),
        Selection::Swift if swift::local_config(demand.repo_spec()) => Ok(()),
        Selection::Swift => Err("unexpected_swift_local_config_request"),
        Selection::PythonConfig if super::platform_load::config(demand.repo_spec()) => Ok(()),
        Selection::PythonConfig => Err("unexpected_python_config_request"),
        Selection::RemoteJdk(config) => {
            if !jdk::registered_config(config) {
                return Err(refused("unexpected_jdk_config"));
            }
            config.verify_spec(demand.repo_spec())
        }
    }
    .map_err(refused)?;
    let observed = unused_route(tx, command, demand).await.map_err(refused)?;
    let route = checked_route(&observed, demand, name).map_err(refused)?;
    if matches!(
        selection,
        Selection::Winsdk
            | Selection::Cc
            | Selection::Compiler
            | Selection::RustTools
            | Selection::Shell
            | Selection::Apple
            | Selection::JavaProxy
            | Selection::LocalJdk
            | Selection::RemoteJdk(_)
            | Selection::PythonConfig
            | Selection::Swift
    ) {
        let platform = tx
            .compute(&RepositoryPlatformKey::new(key.workspace().clone()))
            .await
            .map_err(|_| refused("repository_platform"))?;
        if (platform.os_name(), platform.arch()) != ("linux", "x86_64") {
            return Err(refused("unexpected_repository_platform"));
        }
    }
    if matches!(selection, Selection::Winsdk) {
        verify_innate(tx, demand).await.map_err(refused)?;
        return verify_certificate(tx, route, demand, name)
            .await
            .map_err(refused);
    }

    // The rule ID pins the defining file. Check the extension export and
    // selected module from the actual owner, independently of its unique name.
    let owner_key = HostSelectedExtensionOwnerInputsObservationKey::new(
        key.workspace().clone(),
        key.owner().clone(),
    );
    let Ok(SourcePreparationOutcome::Complete(Ok(inputs))) = tx.compute(&owner_key).await else {
        return Err(refused("owner_observation"));
    };
    let owner = inputs
        .result()
        .as_ref()
        .as_ref()
        .map_err(|_| refused("owner"))?;
    let (label, symbol, context, _) = owner.request().parts();
    let HostSelectedExtensionDefinitionSource::Selected { definition, .. } =
        owner.request().source()
    else {
        return Err(refused("unexpected_owner_source"));
    };
    let module = definition.view();
    let (metadata, extension) = if matches!(selection, Selection::Host) {
        (
            ("platforms", "1.1.0"),
            label == &demand.repo_spec().rule_id.bzl_file && symbol == NAME,
        )
    } else if matches!(selection, Selection::Cc | Selection::Compiler) {
        if !selected_namespace(
            owner,
            route,
            &[
                ("rules_cc", "rules_cc+"),
                (CC, CC_REPO),
                (COMPILER, COMPILER_REPO),
            ],
        ) || !matches!(
            module.identity(),
            HostCanonicalSelectedModuleIdentity::Module {
                name: "rules_cc",
                normalized_version: "0.2.17"
            }
        ) {
            return Err(refused("cc_owner_mapping"));
        }
        (
            ("rules_cc", "0.2.17"),
            symbol == "cc_configure_extension"
                && label == &CanonicalLabel::parse("@@rules_cc+//cc:extensions.bzl").unwrap(),
        )
    } else if matches!(selection, Selection::Apple) {
        let profile = Profile::Apple;
        let metadata = profile.module();
        if !matches!(module.identity(), HostCanonicalSelectedModuleIdentity::Module {
            name, normalized_version
        } if (name, normalized_version) == metadata)
            || !selected_namespace(
                owner,
                route,
                &[
                    ("build_bazel_apple_support", profile.repo()),
                    (APPLE, APPLE_REPO),
                    (APPLE_COMPILER, APPLE_COMPILER_REPO),
                ],
            )
        {
            return Err(refused("apple_owner_mapping"));
        }
        (
            metadata,
            symbol == "apple_cc_configure_extension"
                && label
                    == &CanonicalLabel::parse("@@apple_support+//crosstool:setup.bzl").unwrap(),
        )
    } else if matches!(selection, Selection::LocalJdk | Selection::RemoteJdk(_)) {
        let metadata = Profile::RulesJava.module();
        if !matches!(module.identity(), HostCanonicalSelectedModuleIdentity::Module {
            name, normalized_version
        } if (name, normalized_version) == metadata)
            || !selected_namespace(
                owner,
                route,
                &[(metadata.0, Profile::RulesJava.repo()), (name, repo)],
            )
        {
            return Err(refused("jdk_owner_mapping"));
        }
        jdk::verify_imports(owner, route).map_err(refused)?;
        (
            metadata,
            symbol == "toolchains"
                && label == &CanonicalLabel::parse("@@rules_java+//java:extensions.bzl").unwrap(),
        )
    } else if matches!(selection, Selection::PythonConfig) {
        let metadata = Profile::RulesPython.module();
        if !matches!(module.identity(), HostCanonicalSelectedModuleIdentity::Module {
            name, normalized_version
        } if (name, normalized_version) == metadata)
        {
            return Err(refused("python_config_owner_module"));
        }
        (metadata, python_config::owner_matches(owner, route))
    } else if matches!(selection, Selection::Kotlin) {
        let metadata = Profile::RulesKotlin.module();
        if !matches!(module.identity(), HostCanonicalSelectedModuleIdentity::Module {
            name, normalized_version
        } if (name, normalized_version) == metadata)
        {
            return Err(refused("kotlin_owner_module"));
        }
        kotlin::verify_registration(tx, key.workspace())
            .await
            .map_err(refused)?;
        (metadata, kotlin::owner_matches(owner, route))
    } else if matches!(selection, Selection::Swift) {
        let metadata = Profile::RulesSwift.module();
        if !matches!(module.identity(), HostCanonicalSelectedModuleIdentity::Module {
            name, normalized_version
        } if (name, normalized_version) == metadata)
        {
            return Err(refused("swift_owner_module"));
        }
        swift::verify_registration(tx, key.workspace())
            .await
            .map_err(refused)?;
        (metadata, swift::owner_matches(owner, route))
    } else if matches!(selection, Selection::JavaProxy) {
        let profile = Profile::RulesJava;
        let metadata = profile.module();
        if !matches!(module.identity(), HostCanonicalSelectedModuleIdentity::Module {
            name, normalized_version
        } if (name, normalized_version) == metadata)
            || owner.modules().len() != 1
            || !selected_namespace(
                owner,
                route,
                &[(metadata.0, profile.repo()), (JAVA_PROXY, JAVA_PROXY_REPO)],
            )
        {
            return Err(refused("java_proxy_owner_mapping"));
        }
        let imports = owner.request().validation_parts().0.iter().map(|import| {
            let (local, generated, _) = import.parts();
            (local, generated)
        });
        (metadata, java_proxy_extension(label, symbol, imports))
    } else if matches!(selection, Selection::Shell) {
        let profile = Profile::RulesShell;
        let metadata = profile.module();
        if !matches!(module.identity(), HostCanonicalSelectedModuleIdentity::Module {
            name, normalized_version
        } if (name, normalized_version) == metadata)
            || !selected_namespace(
                owner,
                route,
                &[
                    (metadata.0, profile.repo()),
                    (SHELL, SHELL_REPO),
                    ("platforms", Profile::Platforms.repo()),
                ],
            )
        {
            return Err(refused("shell_owner_mapping"));
        }
        let imports = owner.request().validation_parts().0.iter().map(|import| {
            let (local, generated, _) = import.parts();
            (local, generated)
        });
        (metadata, shell_extension(label, symbol, imports))
    } else {
        (("rules_rust", "0.73.0"), rust_extension(label, symbol))
    };
    if owner.owner() != key.owner()
        || !extension
        || context != label.package().repo()
        || module.canonical_repo() != context
        || module.kind() != HostCanonicalSelectedModuleKind::SelectedRegistry
        || module.associated_module_metadata() != metadata
    {
        return Err(refused("unexpected_owner_definition"));
    }
    let entry = command
        .repository_results
        .entry_for_repository(context)
        .ok_or_else(|| refused("missing_owner_archive"))?;
    let RepositoryMaterializationResult::Success(RepositoryMaterializationSuccess::Immutable {
        generation_root,
        observation_instance,
        path_policy: VerifiedSelectedRegistryArchive,
        ..
    }) = &entry.result
    else {
        return Err(refused("unverified_owner_archive"));
    };
    if module.repo_spec() != Some(&entry.request.repo_spec)
        || command.issued_requests.get(&entry.request.id) != Some(&entry.request)
    {
        return Err(refused("foreign_owner_archive"));
    }
    let observed_file = |path: &str| {
        let file = PathObservationDemand::new(
            PathObservationNamespace::Materialization(*observation_instance),
            NormalizedAbsolutePath::new(generation_root.join(path))
                .map_err(|_| refused("invalid_owner_root"))?,
            PathObservationOperation::FileBytes,
        );
        declaration(&file, &command.path_observations, observed.observations())
            .ok_or_else(|| refused("missing_declaration"))
    };
    let check_file = |path: &str, len: usize, sha: &str| {
        let bytes = observed_file(path)?;
        if bytes.len() != len || hex::encode(Sha256::digest(bytes)) != sha {
            return Err(refused("changed_declaration"));
        }
        Ok(())
    };
    if matches!(selection, Selection::Host) {
        return check_file(
            "host/extension.bzl",
            2620,
            "b7686f14f3dc03f586299247aa30b3eeb85da03ee02d8b7fca0b273c82ae56fb",
        );
    }
    let declarations = match selection {
        Selection::Apple => Some((Profile::Apple, super::registry_read::APPLE_FILES)),
        Selection::PythonConfig => Some((Profile::RulesPython, python_config::DECLARATIONS)),
        Selection::Kotlin => Some((Profile::RulesKotlin, kotlin::DECLARATIONS)),
        _ => None,
    };
    if let Some((profile, files)) = declarations {
        profile.verify(command, &entry.request).map_err(refused)?;
        // Bind the original read witness to this route's observation too.
        for file in files {
            check_file(file.path, file.len, file.sha256)?;
        }
        return verify_certificate(tx, route, demand, name)
            .await
            .map_err(refused);
    }
    if matches!(selection, Selection::LocalJdk | Selection::RemoteJdk(_)) {
        Profile::RulesJava
            .verify(command, &entry.request)
            .map_err(refused)?;
        for &(path, len, sha) in jdk::DECLARATIONS {
            check_file(path, len, sha)?;
        }
        return verify_certificate(tx, route, demand, name)
            .await
            .map_err(refused);
    }
    if matches!(selection, Selection::Swift) {
        Profile::RulesSwift
            .verify(command, &entry.request)
            .map_err(refused)?;
        // Stage::observe already verified the fresh SWIFT_FILES hashes.
        // Require this route to carry the same issued generation and bytes.
        for file in SWIFT_FILES {
            observed_file(file.path)?;
        }
        return verify_certificate(tx, route, demand, name)
            .await
            .map_err(refused);
    }
    if matches!(selection, Selection::JavaProxy) {
        Profile::RulesJava
            .verify(command, &entry.request)
            .map_err(refused)?;
        check_file(
            "java/rules_java_deps.bzl",
            8257,
            "40ce0f5b44b124f9fdc3986d542caa6b3a3213c2abbd4927cdea65ad42f31a23",
        )?;
        return verify_certificate(tx, route, demand, name)
            .await
            .map_err(refused);
    }
    if matches!(selection, Selection::Shell) {
        Profile::RulesShell
            .verify(command, &entry.request)
            .map_err(refused)?;
        check_file(
            "shell/private/extensions/sh_configure.bzl",
            1071,
            "8e1a6f89d8aa44bfcc7d2fe44db0421dcb184affab66459cd50d465bc03dd26b",
        )?;
        check_file(
            "shell/private/repositories/sh_config.bzl",
            4401,
            "795d028cf310d65265ad3d64cbf896567512dcb31b1d4cafa2f8c92eb65ec1a2",
        )?;
        return verify_certificate(tx, route, demand, name)
            .await
            .map_err(refused);
    }
    if matches!(selection, Selection::Cc | Selection::Compiler) {
        // Members of the configured-cli-authentic rules_cc-0.2.17 archive.
        check_file(
            "cc/extensions.bzl",
            7631,
            "a190a467ac48329a76e1a9ccab1fea53519af4bb2202e22346b23fc24dcf9872",
        )?;
        check_file(
            "cc/private/toolchain/cc_configure.bzl",
            6123,
            "43ac76e2d2ab1c5f0446661faa66761ab9d9eb913d3728f0bf25a8b976c16fce",
        )?;
        return verify_certificate(tx, route, demand, name)
            .await
            .map_err(refused);
    }
    // The reviewed root in tools/v2_oracle/bootstrap_dep_info.py pins the
    // explicit rustfmt nightly and all six tool archive digests.
    let root = PathObservationDemand::new(
        PathObservationNamespace::Host,
        NormalizedAbsolutePath::new(key.workspace().as_path().join("MODULE.bazel")).unwrap(),
        PathObservationOperation::FileBytes,
    );
    let bytes = declaration(&root, &command.path_observations, inputs.observations())
        .ok_or_else(|| refused("missing_root_module"))?;
    if bytes.len() != 2780
        || hex::encode(Sha256::digest(bytes))
            != "144c59f5f145825c4c91f0d20df19fca8abf525175974a0a1f760bacbb8ccfdd"
    {
        return Err(refused("changed_root_module"));
    }
    check_file(
        "rust/extensions.bzl",
        17554,
        "442d1ed351f8237ab1081ba43582ceb032fd218d4d6d083896bdaeb3a4040b78",
    )?;
    check_file(
        "rust/private/repository_utils.bzl",
        41175,
        "1fead25a1ef03f25802d0277addd6857b0abf4115c339b87ee4c5e5c7f476b23",
    )?;
    if matches!(selection, Selection::RustTools) {
        check_file(
            "rust/private/repositories.bzl",
            49_771,
            "e8848b1e61ea79b04761bbab843453d6d1aa0e8325cc9727cffbb23f5665250f",
        )?;
    }
    // rust/private/repositories.bzl declares a tools/proxy pair per
    // registration, then the hub.
    verify_certificate(tx, route, demand, name)
        .await
        .map_err(refused)
}

async fn verify_certificate(
    tx: &mut dice::DiceTransaction,
    route: &HostCanonicalRepositoryRoute,
    demand: &RepositoryWorkspaceReservationDemand,
    name: &str,
) -> Result<(), &'static str> {
    let key = demand.key();
    let certificate = HostSelectedExtensionOwnerCertificateObservationKey::new(
        key.workspace().clone(),
        key.owner().clone(),
    );
    let Ok(SourcePreparationOutcome::Complete(Ok(certified))) = tx.compute(&certificate).await
    else {
        return Err("owner_certificate_observation");
    };
    let certificate = certified
        .result()
        .as_ref()
        .as_ref()
        .map_err(|_| "owner_certificate")?;
    let mut rows = certificate.iter();
    let Some((repo, spec, internal, mapping)) = rows.nth(key.ordinal()) else {
        return Err("missing_owner_row");
    };
    if repo != key.repository()
        || spec != demand.repo_spec().as_ref()
        || internal != name
        || mapping.context_repo() != repo
        || !route
            .bzl_repository_mapping()
            .iter()
            .map(|(a, c)| (a, c))
            .eq(mapping.entries().iter())
    {
        return Err("changed_owner_certificate");
    }
    if name == rust_tools::NAME && key.owner().unique_name().as_str() == "rules_rust++rust" {
        return rust_tools::verify_calls(certificate);
    }
    if name == COMPILER {
        let (first, tools, internal, namespace) =
            certificate.iter().next().ok_or("missing_cc_toolchains")?;
        if first.as_str() != CC_REPO
            || internal != CC
            || namespace.context_repo() != first
            || !namespace.entries().iter().eq(mapping.entries().iter())
        {
            return Err("changed_cc_toolchains");
        }
        verify_cc_spec(tools)?;
    }
    if key.owner().unique_name().as_str() == "rules_java++toolchains" {
        return jdk::verify_calls(certificate, key.ordinal());
    }
    if key.owner().unique_name().as_str() == kotlin::OWNER {
        return kotlin::verify_calls(certificate);
    }
    if key.owner().unique_name().as_str() == swift::OWNER {
        return swift::verify_calls(certificate);
    }
    if key.owner().unique_name().as_str() == python_config::OWNER {
        return python_config::verify_calls(certificate);
    }
    if rows.len() != usize::from(matches!(name, CC | APPLE)) {
        return Err("changed_owner_certificate");
    }
    // cc/extensions.bzl:20-22 and crosstool/setup.bzl:7-8 call the
    // toolchains rule first, opposite the import order in MODULE.bazel.
    if let Some((sibling, other, internal, namespace)) = rows.next()
        && (!cc_sibling(
            name,
            sibling.as_str(),
            other,
            internal,
            &spec.rule_id.bzl_file,
        ) || namespace.context_repo() != sibling
            || !namespace.entries().iter().eq(mapping.entries().iter()))
    {
        return Err("changed_cc_sibling");
    }
    Ok(())
}

fn selected_namespace(
    owner: &HostSelectedExtensionOwnerInputs,
    route: &HostCanonicalRepositoryRoute,
    aliases: &[(&str, &str)],
) -> bool {
    let (_, _, context, mapping) = owner.request().parts();
    let (unique, namespace, _, overrides) = owner.request().namespace_parts();
    // Other modules can also import the compiler, so check the defining
    // module's usage without imposing a singleton on all importers.
    unique == owner.owner().unique_name()
        && namespace == context
        && overrides.is_empty()
        && owner.modules().iter().any(|usage| {
            let (repo, _, _, root, _, tags) = usage.parts();
            repo == context && !root && tags.is_empty()
        })
        && aliases.iter().all(|&(alias, repo)| {
            let alias = ApparentRepoName::new(alias).unwrap();
            mapping.get(&alias).is_some_and(|target| {
                target.as_str() == repo && route.mapping_target(&alias) == Some(target)
            })
        })
}

// rules_shell 0.6.1 MODULE.bazel:10-11 imports the only call made by
// shell/private/extensions/sh_configure.bzl:20-26 under its original name.
fn shell_extension<'a>(
    label: &CanonicalLabel,
    symbol: &str,
    imports: impl Iterator<Item = (&'a str, &'a str)>,
) -> bool {
    symbol == "sh_configure"
        && label
            == &CanonicalLabel::parse("@@rules_shell+//shell/private/extensions:sh_configure.bzl")
                .unwrap()
        && imports.eq([(SHELL, SHELL)])
}

// rules_java 9.1.0 MODULE.bazel:120-121 imports the extension's sole
// repository. The extension and its private rule share a defining file.
fn java_proxy_extension<'a>(
    label: &CanonicalLabel,
    symbol: &str,
    imports: impl Iterator<Item = (&'a str, &'a str)>,
) -> bool {
    symbol == JAVA_PROXY
        && label == &CanonicalLabel::parse("@@rules_java+//java:rules_java_deps.bzl").unwrap()
        && imports.eq([(JAVA_PROXY, JAVA_PROXY)])
}

fn cc_sibling(
    first: &str,
    repo: &str,
    spec: &RepoSpec,
    name: &str,
    definition: &CanonicalLabel,
) -> bool {
    let expected = match first {
        CC => (COMPILER_REPO, COMPILER, "cc_autoconf"),
        APPLE => (APPLE_COMPILER_REPO, APPLE_COMPILER, "apple_cc_autoconf"),
        _ => return false,
    };
    (repo, name, spec.rule_id.rule_name.as_str()) == expected
        && &spec.rule_id.bzl_file == definition
        && spec.attributes.is_empty()
}

// Bazel 9.2 bazel_tools/MODULE.bazel:46-48 invokes use_repo_rule once.
// The call retains name, which is removed from the resulting RepoSpec.
fn winsdk_call(tag: &NonrootExtensionTag) -> bool {
    tag.tag_class == "repo"
        && !tag.dev_dependency
        && tag.attributes.len() == 1
        && matches!(tag.attributes.get("name"), Some(NonrootAttributeValue::String(name)) if name.as_str() == WINSDK)
}

async fn verify_innate(
    tx: &mut dice::DiceTransaction,
    demand: &RepositoryWorkspaceReservationDemand,
) -> Result<(), &'static str> {
    let key = demand.key();
    let owner_key = HostSelectedInnateRepositoryOwnerInputsObservationKey::new(
        key.workspace().clone(),
        key.owner().clone(),
    );
    let Ok(SourcePreparationOutcome::Complete(Ok(inputs))) = tx.compute(&owner_key).await else {
        return Err("innate_owner_observation");
    };
    let owner = inputs
        .result()
        .as_ref()
        .as_ref()
        .map_err(|_| "innate_owner")?;
    let (label, symbol, module, mapping) = owner.definition_parts();
    let (unique, context, base, overrides) = owner.namespace_parts();
    let rule = &demand.repo_spec().rule_id;
    let local = ApparentRepoName::new(WINSDK).unwrap();
    if owner.owner() != key.owner()
        || unique != key.owner().unique_name()
        || label != &rule.bzl_file
        || symbol != rule.rule_name.as_str()
        || module != &CanonicalLabel::parse("@@bazel_tools//:MODULE.bazel").unwrap()
        || context != module.package().repo()
        || base.get(&local) != Some(key.repository())
        || mapping.get(&local) != Some(key.repository())
        || !overrides.is_empty()
    {
        return Err("innate_definition");
    }
    let ([tag], [import]) = (owner.tags(), owner.validation_parts().0) else {
        return Err("innate_declaration_count");
    };
    if !winsdk_call(tag) || import.parts() != (WINSDK, WINSDK, &tag.location) {
        return Err("innate_declaration");
    }
    let builtin =
        HostCanonicalRepositoryRouteObservationKey::new(key.workspace().clone(), context.clone());
    let Ok(SourcePreparationOutcome::Complete(Ok(observed))) = tx.compute(&builtin).await else {
        return Err("builtin_observation");
    };
    let route = observed
        .result()
        .as_ref()
        .as_ref()
        .map_err(|_| "builtin_route")?;
    let view = route.view();
    if view.workspace() != key.workspace()
        || view.canonical_repo() != context
        || view.builtin_identity() != Some(BuiltinBazelToolsSnapshot::Bazel9_2.route_identity())
        || !route
            .builtin_repository_mapping()
            .is_some_and(|m| m.iter().eq(mapping.iter()))
    {
        return Err("changed_builtin_route");
    }
    Ok(())
}

fn rust_extension(label: &CanonicalLabel, symbol: &str) -> bool {
    symbol == "rust"
        && label == &CanonicalLabel::parse("@@rules_rust+//rust:extensions.bzl").unwrap()
}

fn declaration<'a>(
    file: &PathObservationDemand,
    current: &'a PathObservationEpoch,
    observed: &PathObservationEpoch,
) -> Option<&'a [u8]> {
    let result = current.get(file)?;
    let PathObservationResult::FileBytes(PathOperationResult::Present(bytes)) = result.as_ref()
    else {
        return None;
    };
    (observed.get(file) == Some(result)).then_some(bytes.as_ref())
}

#[test]
fn locked_python_paths_match_only_the_complete_pair() {
    use std::sync::Arc;

    use slug_bzlmod_v2::source_preparation::RepositoryWorkspaceStableKey;
    use slug_identity_v2::CanonicalRepoName;
    use slug_workspace_v2::NeedPathObservations;

    // Structural shape only. verify_demand checks slots, specs and certificates.
    let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
    let one = |name, ordinal| {
        let key = RepositoryWorkspaceStableKey::new(
            workspace.clone(),
            crate::runtime::dice::physical_root_owner_for_test(),
            CanonicalRepoName::new(name).unwrap(),
            ordinal,
        )
        .unwrap();
        let spec = RepoSpec {
            rule_id: slug_bzlmod_v2::RepoRuleId {
                bzl_file: CanonicalLabel::parse(
                    "@@rules_cc+//cc/private/toolchain:cc_configure.bzl",
                )
                .unwrap(),
                rule_name: "cc_autoconf".into(),
            },
            attributes: Arc::default(),
        };
        let demand =
            RepositoryWorkspaceReservationDemand::new(Arc::new(key), Arc::new(spec)).unwrap();
        SourcePreparationNeeds::repository_workspace_reservation(Arc::new(demand))
    };
    let rust = one(rust_tools::REPO, rust_tools::ORDINAL);
    let cc = one(COMPILER_REPO, 1);
    let other = one(CC_REPO, 0);
    for need in [rust.try_union(&cc).unwrap(), cc.try_union(&rust).unwrap()] {
        let (tools, compiler) = toolchain_pair(&need).unwrap();
        assert_eq!(tools.key().repository().as_str(), rust_tools::REPO);
        assert_eq!(compiler.key().repository().as_str(), COMPILER_REPO);
        assert!(reservation(&need).is_none());
        assert!(toolchain_pair(&need.try_union(&other).unwrap()).is_none());
        let path = SourcePreparationNeeds::path(NeedPathObservations::singleton(
            PathObservationDemand::new(
                PathObservationNamespace::Host,
                workspace.clone(),
                PathObservationOperation::Lstat,
            ),
        ));
        assert!(toolchain_pair(&need.try_union(&path).unwrap()).is_none());
    }
    assert!(toolchain_pair(&rust).is_none());
    assert!(toolchain_pair(&cc.try_union(&other).unwrap()).is_none());
}

#[test]
fn locked_host_reservation_requires_an_unmixed_request_and_exact_route() {
    check_reservation_route(
        HOST_REPO,
        NAME,
        0,
        "@@platforms//host:extension.bzl",
        "host_platform_repo",
    );
}

#[cfg(test)]
fn check_reservation_route(canonical: &str, name: &str, slot: usize, bzl: &str, rule: &str) {
    use std::sync::Arc;

    use slug_bzlmod_v2::OverrideAttributeValue;
    use slug_bzlmod_v2::RepoRuleId;
    use slug_bzlmod_v2::RepoSpec;
    use slug_bzlmod_v2::source_preparation::RepositoryWorkspaceStableKey;
    use slug_identity_v2::CanonicalRepoName;
    use slug_workspace_v2::NeedPathObservations;
    use starlark_map::small_map::SmallMap;

    let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
    let owner = crate::runtime::dice::physical_root_owner_for_test();
    let repo = CanonicalRepoName::new(canonical).unwrap();
    let spec = RepoSpec {
        rule_id: RepoRuleId {
            bzl_file: CanonicalLabel::parse(bzl).unwrap(),
            rule_name: rule.into(),
        },
        attributes: Arc::default(),
    };
    let key =
        RepositoryWorkspaceStableKey::new(workspace.clone(), owner.clone(), repo.clone(), slot)
            .unwrap();
    let demand =
        RepositoryWorkspaceReservationDemand::new(Arc::new(key), Arc::new(spec.clone())).unwrap();
    let one = SourcePreparationNeeds::repository_workspace_reservation(Arc::new(demand));
    let mixed = one
        .try_union(&SourcePreparationNeeds::path(
            NeedPathObservations::singleton(PathObservationDemand::new(
                PathObservationNamespace::Host,
                workspace.clone(),
                PathObservationOperation::Lstat,
            )),
        ))
        .unwrap();
    assert!(reservation(&mixed).is_none());
    let demand = reservation(&one).unwrap();
    let route = |ordinal, internal, spec| {
        HostCanonicalRepositoryRoute::generated(
            workspace.clone(),
            repo.clone(),
            owner.clone(),
            ordinal,
            internal,
            spec,
            repo.clone(),
            SmallMap::from_iter([(ApparentRepoName::new(name).unwrap(), repo.clone())]),
        )
        .unwrap()
    };
    let matches =
        |ordinal, internal, spec| matches_route(&route(ordinal, internal, spec), demand, name);
    assert!(matches(slot, name, spec.clone()));
    assert!(!matches(slot + 1, name, spec.clone()));
    assert!(!matches(slot, "other", spec.clone()));
    let mut extra = spec.clone();
    extra.attributes = Arc::new(SmallMap::from_iter([(
        compact_str::CompactString::new("extra"),
        OverrideAttributeValue::None,
    )]));
    assert!(!matches(slot, name, extra));
    let mut changed = spec;
    changed.rule_id.rule_name = "other".into();
    assert!(!matches(slot, name, changed));
}

#[test]
fn locked_metadata_providers_bind_the_python_config_route() {
    check_reservation_route(
        "rules_python++config+rules_python_internal",
        PYTHON_INTERNAL,
        0,
        "@@rules_python+//python/private:internal_config_repo.bzl",
        "internal_config_repo",
    );
}

#[test]
fn locked_swift_reservation_binds_the_local_configuration_slot() {
    // swift/repositories.bzl:255–266. The preceding rules_shell archive
    // is a sibling of the configuration and has no writer grant here.
    check_reservation_route(
        swift::REPO,
        swift::NAME,
        14,
        "@@rules_swift+//swift/internal:swift_autoconfiguration.bzl",
        "swift_autoconfiguration",
    );
}

#[test]
fn locked_toolchains_reservation_distinguishes_extension_rule_and_export() {
    let extension = CanonicalLabel::parse("@@rules_rust+//rust:extensions.bzl").unwrap();
    let bzl = "@@rules_rust+//rust/private:repository_utils.bzl";
    let rule = CanonicalLabel::parse(bzl).unwrap();
    assert!(rust_extension(&extension, "rust"));
    assert!(!rust_extension(&rule, "rust"));
    assert!(!rust_extension(&extension, "rust_host_tools"));
    assert!(!rust_extension(&extension, "toolchain_repository_hub"));
    check_reservation_route(
        TOOLCHAINS_REPO,
        TOOLCHAINS,
        TOOLCHAINS_ORDINAL,
        bzl,
        "toolchain_repository_hub",
    );
}

#[test]
fn locked_shell_reservation_requires_one_unrenamed_import_and_the_extension_export() {
    let extension =
        CanonicalLabel::parse("@@rules_shell+//shell/private/extensions:sh_configure.bzl").unwrap();
    let bzl = "@@rules_shell+//shell/private/repositories:sh_config.bzl";
    let rule = CanonicalLabel::parse(bzl).unwrap();
    let import = (SHELL, SHELL);
    assert!(shell_extension(
        &extension,
        "sh_configure",
        [import].into_iter()
    ));
    assert!(!shell_extension(
        &rule,
        "sh_configure",
        [import].into_iter()
    ));
    assert!(!shell_extension(
        &extension,
        "sh_config",
        [import].into_iter()
    ));
    for imports in [
        &[][..],
        &[(SHELL, "other")],
        &[("other", SHELL)],
        &[import, import],
    ] {
        assert!(!shell_extension(
            &extension,
            "sh_configure",
            imports.iter().copied()
        ));
    }
    check_reservation_route(SHELL_REPO, SHELL, 0, bzl, "sh_config");
}

#[test]
fn locked_java_proxy_reservation_requires_the_self_import_and_its_private_rule() {
    let bzl = "@@rules_java+//java:rules_java_deps.bzl";
    let extension = CanonicalLabel::parse(bzl).unwrap();
    let rule = "_compatibility_proxy_repo_rule";
    let import = (JAVA_PROXY, JAVA_PROXY);
    assert!(java_proxy_extension(
        &extension,
        JAVA_PROXY,
        [import].into_iter()
    ));
    assert!(!java_proxy_extension(
        &extension,
        rule,
        [import].into_iter()
    ));
    let cc = CanonicalLabel::parse("@@rules_cc+//cc:extensions.bzl").unwrap();
    assert!(!java_proxy_extension(&cc, JAVA_PROXY, [import].into_iter()));
    for imports in [
        &[][..],
        &[(JAVA_PROXY, "other")],
        &[("other", JAVA_PROXY)],
        &[import, import],
    ] {
        assert!(!java_proxy_extension(
            &extension,
            JAVA_PROXY,
            imports.iter().copied()
        ));
    }
    check_reservation_route(JAVA_PROXY_REPO, JAVA_PROXY, 0, bzl, rule);
}

#[test]
fn locked_cc_reservation_distinguishes_first_call_and_compiler_sibling() {
    use std::sync::Arc;

    use slug_bzlmod_v2::OverrideAttributeValue;
    use slug_bzlmod_v2::RepoRuleId;

    let bzl = "@@rules_cc+//cc/private/toolchain:cc_configure.bzl";
    let definition = CanonicalLabel::parse(bzl).unwrap();
    let mut spec = RepoSpec {
        rule_id: RepoRuleId {
            bzl_file: definition.clone(),
            rule_name: "cc_autoconf".into(),
        },
        attributes: Arc::default(),
    };
    let matches = |repo, spec: &RepoSpec, name| cc_sibling(CC, repo, spec, name, &definition);
    assert!(matches(COMPILER_REPO, &spec, COMPILER));
    assert!(!matches(CC_REPO, &spec, COMPILER));
    assert!(!matches(COMPILER_REPO, &spec, CC));
    assert!(verify_cc_spec(&spec).is_err());
    let mut changed = spec.clone();
    changed.rule_id.bzl_file = CanonicalLabel::parse("@@rules_cc+//cc:extensions.bzl").unwrap();
    assert!(!matches(COMPILER_REPO, &changed, COMPILER));
    let mut extra = spec.clone();
    Arc::make_mut(&mut extra.attributes).insert("extra".into(), OverrideAttributeValue::None);
    assert!(!matches(COMPILER_REPO, &extra, COMPILER));
    spec.rule_id.rule_name = "cc_autoconf_toolchains".into();
    assert!(!matches(COMPILER_REPO, &spec, COMPILER));
    assert!(verify_cc_spec(&spec).is_ok());
    check_reservation_route(CC_REPO, CC, 0, bzl, "cc_autoconf_toolchains");
}

#[test]
fn locked_apple_reservation_distinguishes_toolchains_and_the_ungranted_compiler() {
    use std::sync::Arc;

    use slug_bzlmod_v2::RepoRuleId;

    let bzl = "@@apple_support+//crosstool:setup_internal.bzl";
    let definition = CanonicalLabel::parse(bzl).unwrap();
    let mut spec = RepoSpec {
        rule_id: RepoRuleId {
            bzl_file: definition.clone(),
            rule_name: "apple_cc_autoconf".into(),
        },
        attributes: Arc::default(),
    };
    let sibling = |first, spec: &RepoSpec| {
        cc_sibling(
            first,
            APPLE_COMPILER_REPO,
            spec,
            APPLE_COMPILER,
            &definition,
        )
    };
    assert!(sibling(APPLE, &spec));
    assert!(!sibling(CC, &spec));
    assert!(verify_apple_spec(&spec).is_err());
    spec.rule_id.bzl_file = CanonicalLabel::parse("@@apple_support+//crosstool:setup.bzl").unwrap();
    assert!(!sibling(APPLE, &spec));
    spec.rule_id.bzl_file = definition.clone();
    spec.rule_id.rule_name = "cc_autoconf".into();
    assert!(!sibling(APPLE, &spec));
    spec.rule_id.rule_name = "apple_cc_autoconf_toolchains".into();
    assert!(!sibling(APPLE, &spec));
    assert!(verify_apple_spec(&spec).is_ok());
    check_reservation_route(APPLE_REPO, APPLE, 0, bzl, "apple_cc_autoconf_toolchains");
}

#[test]
fn locked_winsdk_reservation_requires_the_single_name_only_innate_call() {
    use std::sync::Arc;

    use slug_bzlmod_v2::LogicalModuleFileId;
    use slug_bzlmod_v2::LogicalSpan;
    use starlark_map::small_map::SmallMap;

    let mut tag = NonrootExtensionTag {
        tag_class: "repo".into(),
        dev_dependency: false,
        attributes: Arc::new(SmallMap::from_iter([(
            compact_str::CompactString::new("name"),
            NonrootAttributeValue::String(WINSDK.into()),
        )])),
        location: LogicalSpan {
            file: LogicalModuleFileId("MODULE.bazel".into()),
            start_line: 48,
            start_column: 1,
            end_line: 48,
            end_column: 47,
        },
    };
    assert!(winsdk_call(&tag));
    tag.dev_dependency = true;
    assert!(!winsdk_call(&tag));
    tag.dev_dependency = false;
    tag.tag_class = "winsdk_configure".into();
    assert!(!winsdk_call(&tag));
    tag.tag_class = "repo".into();
    let mut changed = tag.clone();
    Arc::make_mut(&mut changed.attributes)
        .insert("name".into(), NonrootAttributeValue::String("other".into()));
    assert!(!winsdk_call(&changed));
    Arc::make_mut(&mut tag.attributes).insert("extra".into(), NonrootAttributeValue::None);
    assert!(!winsdk_call(&tag));
    check_reservation_route(
        WINSDK_REPO,
        WINSDK,
        0,
        "@@bazel_tools//tools/res:winsdk_configure.bzl",
        "winsdk_configure",
    );
}

#[test]
fn locked_host_declaration_needs_same_generation_and_bytes_on_both_sides() {
    use std::sync::Arc;

    use slug_workspace_v2::PathObservationInstanceId;

    let file = |id| {
        PathObservationDemand::new(
            PathObservationNamespace::Materialization(PathObservationInstanceId::new(id)),
            NormalizedAbsolutePath::new("/platforms/host/extension.bzl").unwrap(),
            PathObservationOperation::FileBytes,
        )
    };
    let epoch = |id, bytes: &[u8]| {
        PathObservationEpoch::new([(
            file(id),
            PathObservationResult::FileBytes(PathOperationResult::Present(Arc::from(bytes))),
        )])
        .unwrap()
    };
    let current = epoch(1, b"source");
    assert_eq!(
        declaration(&file(1), &current, &epoch(1, b"source")),
        Some(b"source".as_slice())
    );
    assert!(declaration(&file(1), &current, &epoch(2, b"source")).is_none());
    assert!(declaration(&file(1), &current, &epoch(1, b"changed")).is_none());
}
