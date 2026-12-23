//! Compare a live claim. Only an independently admitted fresh command can launch.
use std::path::Path;
use std::sync::OnceLock;

use dice::DiceComputations;
use dupe::Dupe;
use slug_bzlmod_v2::HostRepositoryLabelPathSource;
use slug_bzlmod_v2::ObservedSelectedLabelSource;
use slug_bzlmod_v2::RepositoryMaterialization;
use slug_bzlmod_v2::SelectedLabelSourceKey;
use slug_bzlmod_v2::SelectedLabelSourceTransform;
use slug_bzlmod_v2::SourcePreparationOutcome;
use slug_identity_v2::CanonicalLabel;
use slug_loading_v2::ObservedSelectedExtensionScratchPrefix;
use slug_workspace_v2::PathObservationNamespace;

use super::WorkspaceRuntime;
use super::genuine_root;
use crate::runtime::installed_cquery_admission::InstalledCqueryAdmission;

#[path = "locked_query/frontier.rs"]
mod frontier;
#[path = "locked_query/generate.rs"]
mod generate;
#[path = "locked_query/hub_files.rs"]
mod hub_files;
#[path = "locked_query/outputs.rs"]
mod outputs;
#[path = "locked_query/prepared.rs"]
mod prepared;
#[path = "locked_query/qualification.rs"]
mod qualification;
#[path = "locked_query/repositories.rs"]
mod repositories;
#[path = "locked_query/routes.rs"]
mod routes;
#[path = "locked_query/toolchain_spec.rs"]
mod toolchain_spec;

pub(in crate::runtime::dice) use frontier::verify_frontier;
pub(in crate::runtime::dice) use hub_files::APPLE_REPO;
pub(in crate::runtime::dice) use hub_files::APPLE_SOURCE;
pub(in crate::runtime::dice) use hub_files::CC_REPO;
pub(in crate::runtime::dice) use hub_files::CC_TEMPLATE;
pub(in crate::runtime::dice) use hub_files::HOST_CONSTRAINTS;
pub(in crate::runtime::dice) use hub_files::HOST_REPO;
pub(in crate::runtime::dice) use hub_files::JAVA_PROXY_REPO;
pub(in crate::runtime::dice) use hub_files::JDK_REPO;
pub(in crate::runtime::dice) use hub_files::KOTLIN_REPO;
pub(in crate::runtime::dice) use hub_files::KOTLIN_TEMPLATES;
pub(in crate::runtime::dice) use hub_files::PYTHON_CONFIG_REPO;
pub(in crate::runtime::dice) use hub_files::PYTHON_HUB_REPO;
pub(in crate::runtime::dice) use hub_files::REMOTE_JDKS;
pub(in crate::runtime::dice) use hub_files::RemoteJdk;
pub(in crate::runtime::dice) use hub_files::SHELL_REPO;
pub(in crate::runtime::dice) use hub_files::SWIFT_REPO;
pub(in crate::runtime::dice) use hub_files::UV_BUILD;
pub(in crate::runtime::dice) use hub_files::UV_REPO;
pub(in crate::runtime::dice) use hub_files::WINSDK_REPO;
pub(in crate::runtime::dice) use hub_files::jdk_message;
pub(in crate::runtime::dice) use hub_files::verify_apple_build;
pub(in crate::runtime::dice) use hub_files::verify_apple_spec;
pub(in crate::runtime::dice) use hub_files::verify_batch;
pub(in crate::runtime::dice) use hub_files::verify_cc_build;
pub(in crate::runtime::dice) use hub_files::verify_cc_source;
pub(in crate::runtime::dice) use hub_files::verify_cc_spec;
pub(in crate::runtime::dice) use hub_files::verify_host_spec;
pub(in crate::runtime::dice) use hub_files::verify_java_proxy;
pub(in crate::runtime::dice) use hub_files::verify_java_proxy_spec;
pub(in crate::runtime::dice) use hub_files::verify_jdk_build;
pub(in crate::runtime::dice) use hub_files::verify_jdk_prefix;
pub(in crate::runtime::dice) use hub_files::verify_jdk_spec;
pub(in crate::runtime::dice) use hub_files::verify_kotlin_source;
pub(in crate::runtime::dice) use hub_files::verify_kotlin_spec;
pub(in crate::runtime::dice) use hub_files::verify_python_config_file;
pub(in crate::runtime::dice) use hub_files::verify_python_config_spec;
pub(in crate::runtime::dice) use hub_files::verify_python_hub_build;
pub(in crate::runtime::dice) use hub_files::verify_python_hub_rule;
pub(in crate::runtime::dice) use hub_files::verify_realization;
pub(in crate::runtime::dice) use hub_files::verify_shell_build;
pub(in crate::runtime::dice) use hub_files::verify_shell_spec;
pub(in crate::runtime::dice) use hub_files::verify_swift_build;
pub(in crate::runtime::dice) use hub_files::verify_swift_spec;
pub(in crate::runtime::dice) use hub_files::verify_toolchains_build;
pub(in crate::runtime::dice) use hub_files::verify_uv_spec;
pub(in crate::runtime::dice) use hub_files::verify_winsdk_spec;
pub(in crate::runtime::dice) use outputs::string_array;
pub(in crate::runtime::dice) use prepared::verify as verify_prepared;
pub(in crate::runtime::dice) use qualification::ConfiguredReceipt;
pub(in crate::runtime::dice) use qualification::FileReceipt;
pub(in crate::runtime::dice) use qualification::GeneratedReceipt;
pub(in crate::runtime::dice) use qualification::LaunchPermit;
pub(in crate::runtime::dice) use qualification::LockedQueryRequest;
pub(in crate::runtime::dice) use qualification::OwnerContinuation;
pub(in crate::runtime::dice) use qualification::OwnerReceipt;
pub(in crate::runtime::dice) use repositories::verify_repositories;
pub(in crate::runtime::dice) use routes::verify_routes;
pub(in crate::runtime::dice) use toolchain_spec::TOOLCHAINS_ORDINAL;
pub(in crate::runtime::dice) use toolchain_spec::TOOLCHAINS_REPO;
pub(in crate::runtime::dice) use toolchain_spec::verify_toolchains_spec;

pub(in crate::runtime::dice) use crate::runtime::installed_cquery_admission::ConfiguredGoal;

type Verdict = Result<(), &'static str>;

pub(in crate::runtime::dice) struct Comparison {
    expected: InstalledCqueryAdmission,
    // Never retain a checkpoint, its source tree or command authority.
    result: OnceLock<Verdict>,
}

impl WorkspaceRuntime {
    pub(in crate::runtime::dice) fn compare_blocked_query(&mut self, expected: &'static [u8]) {
        assert!(self.installed_cquery_admission.is_none() && !self.installed_bootstrap_build);
        assert!(
            self.general_workspaces
                .as_ref()
                .is_some_and(|r| r.has_unstaged_installed_launcher())
        );
        assert!(self.blocked_query_comparison.is_none());
        self.blocked_query_comparison = Some(Box::new(Comparison {
            expected: InstalledCqueryAdmission::parse(expected).expect("reviewed Execute pins"),
            result: OnceLock::new(),
        }));
    }

    pub(in crate::runtime::dice) fn blocked_query_result(&self) -> Option<Verdict> {
        self.blocked_query_comparison
            .as_ref()?
            .result
            .get()
            .copied()
    }
}

impl Comparison {
    pub(in crate::runtime::dice) async fn observe(
        &self,
        ctx: &mut DiceComputations<'_>,
        observed: &ObservedSelectedExtensionScratchPrefix,
    ) {
        let result = self.compare(ctx, observed).await;
        assert!(
            self.result.set(result).is_ok(),
            "repeated blocked Query claim"
        );
    }

    pub(in crate::runtime::dice) async fn compare(
        &self,
        ctx: &mut DiceComputations<'_>,
        observed: &ObservedSelectedExtensionScratchPrefix,
    ) -> Verdict {
        self.expected
            .compare_first_query(observed, genuine_root::inputs_tool_policy()?)?;
        let arguments = observed.prefix().process().arguments();
        if !genuine_root::query_shape(arguments.len(), |i| {
            (
                genuine_root::operand_kind(&arguments[i]),
                arguments[i].spelling(),
            )
        }) {
            return Err("locked_query_grammar");
        }
        check_root_input(ctx, observed, 3, "Cargo.Bazel.lock", false).await?;
        check_tools(ctx, observed, 9, 11).await
    }
}

async fn check_root_input(
    ctx: &mut DiceComputations<'_>,
    observed: &ObservedSelectedExtensionScratchPrefix,
    index: usize,
    file: &str,
    parent: bool,
) -> Verdict {
    let lock = recheck(ctx, observed, index).await?;
    let workspace = observed.prefix().workspace().as_path();
    if !matches!(lock.recipe().source(), HostRepositoryLabelPathSource::Root(root) if root.as_path() == workspace)
        || lock.image_key().namespace() != PathObservationNamespace::Host
        || lock.image_key().anchor_root().as_path() != workspace
        || !matches!(
            (parent, lock.recipe().transforms()),
            (false, []) | (true, [SelectedLabelSourceTransform::Parent])
        )
        || lock.recipe().label() != &CanonicalLabel::parse(&format!("@@//:{file}")).unwrap()
        || lock.selected_file().as_path().strip_prefix(workspace).ok()
            != Some(Path::new(if parent { "" } else { file }))
    {
        return Err("root_label_binding");
    }
    Ok(())
}

async fn check_tools(
    ctx: &mut DiceComputations<'_>,
    observed: &ObservedSelectedExtensionScratchPrefix,
    cargo_index: usize,
    rustc_index: usize,
) -> Verdict {
    let cargo = recheck(ctx, observed, cargo_index).await?;
    let rustc = recheck(ctx, observed, rustc_index).await?;
    if cargo.repository() != rustc.repository() {
        return Err("tool_generation_mismatch");
    }
    let marker = CanonicalLabel::parse(
        "@@rules_rust++rust_host_tools+slug_rust_host_tools//:slug_rust_host_tools",
    )
    .unwrap();
    for (source, child) in [(cargo, "bin/cargo"), (rustc, "bin/rustc")] {
        let recipe = source.recipe();
        if recipe.label() != &marker {
            return Err("tool_marker");
        }
        if !matches!(recipe.transforms(), [SelectedLabelSourceTransform::Parent, step] if step.child() == Some(child))
        {
            return Err("tool_derivation");
        }
        let Some((
            request,
            RepositoryMaterialization::Immutable {
                canonical_repo,
                repo_spec,
                generation_root,
                observation_instance,
                ..
            },
        )) = source.repository()
        else {
            return Err("tool_generation_missing");
        };
        if !matches!(recipe.source(), HostRepositoryLabelPathSource::External(route) if route.is_immutable_materialization())
            || canonical_repo != marker.package().repo()
            || canonical_repo != &request.id.canonical_repo
            || repo_spec != &request.repo_spec
            || source.image_key().anchor_root().as_path() != generation_root
            || source.image_key().namespace()
                != PathObservationNamespace::Materialization(*observation_instance)
            || source
                .selected_file()
                .as_path()
                .strip_prefix(generation_root)
                .ok()
                != Some(Path::new(child))
        {
            return Err("tool_generation_binding");
        }
    }
    Ok(())
}

// Resolve only the issued recipe in this transaction. An outstanding Need
// fails the comparison and must never reach the command progress loop.
async fn recheck<'a>(
    ctx: &mut DiceComputations<'_>,
    observed: &'a ObservedSelectedExtensionScratchPrefix,
    index: usize,
) -> Result<&'a ObservedSelectedLabelSource, &'static str> {
    let issued = observed
        .issued_process_label(index)
        .ok_or("missing_issued_input")?;
    let key = SelectedLabelSourceKey::new(issued.recipe().dupe());
    match slug_loading_v2::compute_selected_label_source(ctx, &key).await {
        Ok(SourcePreparationOutcome::Complete(Ok(current))) if &current == issued => Ok(issued),
        Ok(SourcePreparationOutcome::Complete(Ok(_))) => Err("changed_input"),
        Ok(SourcePreparationOutcome::Need(_)) => Err("new_source_need"),
        Ok(SourcePreparationOutcome::Complete(Err(_))) | Err(_) => Err("source_recheck_failed"),
    }
}
