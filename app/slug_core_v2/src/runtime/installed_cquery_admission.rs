//! Runtime sources and Execute sites embedded in a protected install.
use std::path::Path;

use anyhow::Context;
use anyhow::ensure;
use dupe::Dupe;
use sha2::Digest;
use sha2::Sha256;
use slug_bzlmod_v2::GuestLabelDataPolicy;
use slug_bzlmod_v2::GuestNamespaceLimits;
use slug_bzlmod_v2::GuestNamespacePolicy;
use slug_bzlmod_v2::MAX_SELECTED_SCRATCH_PROCESSES;
use slug_bzlmod_v2::RuntimeSourceDeclarationInput;
use slug_bzlmod_v2::RuntimeSourceDeclarationPolicy;
use slug_bzlmod_v2::RuntimeSourceGuestMappingInput;
use slug_bzlmod_v2::RuntimeSourceLimits;
use slug_bzlmod_v2::RuntimeSourceSelectorInput;
use slug_bzlmod_v2::SelectedScratchBlob;
use slug_bzlmod_v2::SelectedScratchOperand;
use slug_bzlmod_v2::SelectedToolOperand;
use slug_bzlmod_v2::SelectedToolRole;
use slug_bzlmod_v2::SelectedToolSourcesPolicy;
use slug_identity_v2::CanonicalLabel;
use slug_identity_v2::CanonicalRepoName;
use slug_loading_v2::ObservedExtensionExecuteSite;
use slug_loading_v2::ObservedSelectedExtensionScratchPrefix;
use slug_workspace_v2::ElfMetadataPolicy;
use slug_workspace_v2::ImageChargedPath;
use slug_workspace_v2::ImageDescriptorBudget;
use slug_workspace_v2::NormalizedAbsolutePath;

use super::dice::NativeDemandSessionError;

const MAX_ADMISSION_BYTES: usize = 64 * 1024;

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
mod compiler_probe;

// The caller chooses a stopping point before inspecting the configured graph.
// A different goal always requires a separately pinned policy file.
// The order is the original root's progression. Each policy includes all
// earlier stages and stops before granting the next one.
#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum ConfiguredGoal {
    ObserveReservation,
    ConsumeHub,
    ConsumeRegistry,
    ConsumeHost,
    ConsumeToolchains,
    ConsumeBaseRegistry,
    ConsumeWinSdk,
    ConsumeCcToolchains,
    ConsumeShell,
    ConsumeApple,
    ConsumeProtoJava,
    ConsumeJavaProxy,
    ConsumeLocalJdk,
    ConsumeRemoteJdks,
    ConsumePython,
    ConsumePythonHub,
    ConsumeUv,
    ConsumeKotlin,
    ConsumeKotlinCapabilities,
    ConsumeSwift,
    ConsumeSwiftLocal,
    ConsumePlatformMetadata,
    ConsumeMetadataProviders,
    ConsumePythonConfig,
    ConsumePythonPaths,
    ConsumeToolchainPair,
    ConsumeRustcArchive,
    ConsumeRustToolsArchives,
    ConsumeRustToolsFiles,
    ConsumeRustToolsGeneration,
    ConsumeRustToolsPackage,
    ConsumeRustToolsGlob,
    ConsumeRustToolsLibraries,
    ConsumeRustToolsTargets,
    ConsumeCompilerInputs,
    ConsumeCompilerProbe,
    ConsumeCompilerTools,
    ConsumeCompilerTemplates,
}

pub(super) struct InstalledCqueryAdmission {
    sources: Vec<RuntimeSourceDeclarationInput<'static>>,
    executions: Vec<ExecuteAdmission>,
}

#[derive(PartialEq, Eq)]
struct ExecuteSite {
    owner: CanonicalRepoName,
    label: CanonicalLabel,
    sha256: [u8; 32],
    start: u32,
    end: u32,
    ordinal: usize,
}

struct ExecuteAdmission {
    site: ExecuteSite,
    generator: [u8; 32],
    verb: &'static str,
    argument_count: u16,
    tools: SelectedToolSourcesPolicy,
}

enum ExecuteMismatch<'a> {
    Site(&'a ObservedExtensionExecuteSite),
    Refused(&'static str),
}

impl InstalledCqueryAdmission {
    // Tab-separated source rows name an explicit host path.
    // Execute rows pin owner, canonical call site, SHA-256, half-open byte
    // span, ordinal, generator SHA-256, verb, argument count, and optional
    // Cargo/Rustc indices.
    pub(super) fn parse(bytes: &'static [u8]) -> anyhow::Result<Self> {
        ensure!(
            bytes.len() <= MAX_ADMISSION_BYTES,
            "installed cquery admission exceeds its byte bound"
        );
        let mut lines = std::str::from_utf8(bytes)?.lines();
        ensure!(
            lines.next() == Some("slug-cquery-admission-v1"),
            "unknown installed cquery admission"
        );
        let mut sources = Vec::new();
        let mut executions: Vec<ExecuteAdmission> = Vec::new();
        for (index, line) in lines.enumerate() {
            let mut fields = line.split('\t');
            let kind = fields.next().unwrap_or_default();
            let mut field = || {
                fields
                    .next()
                    .filter(|text| !text.is_empty())
                    .context("missing installed cquery admission field")
            };
            if kind == "execute" {
                let admission = ExecuteAdmission::parse(&mut field)
                    .with_context(|| format!("invalid Execute admission row {}", index + 2))?;
                ensure!(
                    executions
                        .iter()
                        .all(|record| record.site != admission.site),
                    "duplicate installed Execute site"
                );
                executions.push(admission);
            } else {
                sources.push(RuntimeSourceDeclarationInput {
                    source: source(kind, field()?)?,
                    guest_mapping: RuntimeSourceGuestMappingInput::OriginalSource,
                });
            }
            ensure!(
                fields.next().is_none(),
                "extra field in admission row {}",
                index + 2
            );
        }
        ensure!(
            !executions.is_empty(),
            "installed admission has no Execute sites"
        );
        ensure!(
            sources.len() <= RuntimeSourceLimits::default().max_declarations,
            "too many installed runtime source declarations"
        );
        Ok(Self {
            sources,
            executions,
        })
    }

    pub(super) fn policies(
        &self,
        workspace: &NormalizedAbsolutePath,
        budget: &ImageDescriptorBudget,
    ) -> anyhow::Result<(RuntimeSourceDeclarationPolicy, GuestNamespacePolicy)> {
        let workspace = ImageChargedPath::pin_existing(workspace.dupe(), budget)?;
        let runtime = RuntimeSourceDeclarationPolicy::new(
            &workspace,
            &self.sources,
            RuntimeSourceLimits::default(),
            budget,
        )?;
        let guest = GuestNamespacePolicy::new(
            1001,
            1002,
            1001,
            1002,
            9,
            7,
            8,
            0o755,
            GuestNamespaceLimits::default(),
        )?
        .with_label_data(GuestLabelDataPolicy::IssuedFileLeaves { max_witnesses: 64 })?;
        Ok((runtime, guest))
    }

    pub(super) fn tool_policy(
        &self,
        observed: &ObservedSelectedExtensionScratchPrefix,
    ) -> Result<(SelectedToolSourcesPolicy, bool), NativeDemandSessionError> {
        let prefix = observed.prefix();
        let owner = prefix.owner().unique_name();
        let (admission, _) = self
            .matching_execute(observed)
            .map_err(|error| match error {
                ExecuteMismatch::Site(site) => {
                    NativeDemandSessionError::Computation(anyhow::anyhow!(
                        "unadmitted {owner} Execute {} at {}:{}..{}",
                        prefix.process_index(),
                        site.label(),
                        site.start(),
                        site.end(),
                    ))
                }
                ExecuteMismatch::Refused(reason) => {
                    NativeDemandSessionError::SelectedExtensionCheckpointRefused {
                        ordinal: prefix.process_index(),
                        stage: "tool_admission",
                        reason: reason.into(),
                    }
                }
            })?;
        Ok((
            admission.tools,
            self.has_immediate_successor(owner, prefix.process_index()),
        ))
    }

    // A pinned preparation policy is deliberately insufficient for a launch.
    // Reject even non-adjacent or unrelated extra Execute rows here.
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn parse_single_query_launch(
        bytes: &'static [u8],
        expected: SelectedToolSourcesPolicy,
    ) -> anyhow::Result<Self> {
        let body = bytes
            .strip_prefix(b"slug-locked-query-launch-v1\n")
            .context("missing locked Query launch authorization")?;
        let policy = Self::parse(body)?;
        let [query] = policy.executions.as_slice() else {
            anyhow::bail!("expected exactly one locked Query Execute");
        };
        query
            .require_first_query(expected)
            .map_err(anyhow::Error::msg)?;
        Ok(policy)
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn parse_query_handoff(
        bytes: &'static [u8],
        expected: SelectedToolSourcesPolicy,
    ) -> anyhow::Result<Self> {
        let body = bytes
            .strip_prefix(b"slug-locked-query-handoff-v1\n")
            .context("missing locked Query handoff authorization")?;
        Self::parse_locked_pair(body, expected)
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn parse_locked_pair_launch(
        bytes: &'static [u8],
        expected: SelectedToolSourcesPolicy,
    ) -> anyhow::Result<Self> {
        let body = bytes
            .strip_prefix(b"slug-locked-pair-launch-v1\n")
            .context("missing locked pair launch authorization")?;
        Self::parse_locked_pair(body, expected)
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn parse_locked_owner(
        bytes: &'static [u8],
        expected: SelectedToolSourcesPolicy,
    ) -> anyhow::Result<Self> {
        let body = bytes
            .strip_prefix(b"slug-locked-owner-v1\n")
            .context("missing locked owner authorization")?;
        Self::parse_locked_pair(body, expected)
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn parse_locked_configured(
        bytes: &'static [u8],
        expected: SelectedToolSourcesPolicy,
        goal: ConfiguredGoal,
        environment: &slug_bzlmod_v2::RepositoryEnvironmentSnapshot,
    ) -> anyhow::Result<Self> {
        use ConfiguredGoal::*;
        let (prefix, reason) = match goal {
            ObserveReservation => (
                "slug-locked-configured-v1\n",
                "missing locked configured authorization",
            ),
            ConsumeHub => ("slug-locked-hub-v1\n", "missing locked hub authorization"),
            ConsumeRegistry => (
                "slug-locked-registry-v1\n",
                "missing locked registry authorization",
            ),
            ConsumeHost => ("slug-locked-host-v1\n", "missing locked host authorization"),
            ConsumeToolchains => (
                "slug-locked-toolchains-v1\n",
                "missing locked toolchains authorization",
            ),
            ConsumeBaseRegistry => (
                "slug-locked-base-registry-v1\n",
                "missing locked base registry authorization",
            ),
            ConsumeWinSdk => (
                "slug-locked-winsdk-v1\n",
                "missing locked winsdk authorization",
            ),
            ConsumeCcToolchains => (
                "slug-locked-cc-toolchains-v1\n",
                "missing locked cc toolchains authorization",
            ),
            ConsumeShell => (
                "slug-locked-shell-v1\n",
                "missing locked shell authorization",
            ),
            ConsumeApple => (
                "slug-locked-apple-v1\n",
                "missing locked apple authorization",
            ),
            ConsumeProtoJava => (
                "slug-locked-proto-java-v1\n",
                "missing locked proto java authorization",
            ),
            ConsumeJavaProxy => (
                "slug-locked-java-proxy-v1\n",
                "missing locked java proxy authorization",
            ),
            ConsumeLocalJdk => (
                "slug-locked-local-jdk-v1\n",
                "missing locked local jdk authorization",
            ),
            ConsumeRemoteJdks => (
                "slug-locked-remote-jdks-v1\n",
                "missing locked remote jdks authorization",
            ),
            ConsumePython => (
                "slug-locked-python-v1\n",
                "missing locked python authorization",
            ),
            ConsumePythonHub => (
                "slug-locked-python-hub-v1\n",
                "missing locked python hub authorization",
            ),
            ConsumeUv => ("slug-locked-uv-v1\n", "missing locked uv authorization"),
            ConsumeKotlin => (
                "slug-locked-kotlin-v1\n",
                "missing locked kotlin authorization",
            ),
            ConsumeKotlinCapabilities => (
                "slug-locked-kotlin-capabilities-v1\n",
                "missing locked kotlin capabilities authorization",
            ),
            ConsumeSwift => (
                "slug-locked-swift-v1\n",
                "missing locked swift authorization",
            ),
            ConsumeSwiftLocal => (
                "slug-locked-swift-local-v1\n",
                "missing locked swift local authorization",
            ),
            ConsumePlatformMetadata => (
                "slug-locked-platform-metadata-v1\n",
                "missing locked platform metadata authorization",
            ),
            ConsumeMetadataProviders => (
                "slug-locked-metadata-providers-v1\n",
                "missing locked metadata providers authorization",
            ),
            ConsumePythonConfig => (
                "slug-locked-python-config-v1\n",
                "missing locked python config authorization",
            ),
            ConsumePythonPaths => (
                "slug-locked-python-paths-v1\n",
                "missing locked python paths authorization",
            ),
            ConsumeToolchainPair => (
                "slug-locked-toolchain-pair-v1\n",
                "missing locked toolchain pair authorization",
            ),
            ConsumeRustcArchive => (
                "slug-locked-rustc-archive-v1\n",
                "missing locked rustc archive authorization",
            ),
            ConsumeRustToolsArchives => (
                "slug-locked-rust-tools-archives-v1\n",
                "missing locked rust tools archives authorization",
            ),
            ConsumeRustToolsFiles => (
                "slug-locked-rust-tools-files-v1\n",
                "missing locked rust tools files authorization",
            ),
            ConsumeRustToolsGeneration => (
                "slug-locked-rust-tools-generation-v1\n",
                "missing locked rust tools generation authorization",
            ),
            ConsumeRustToolsPackage => (
                "slug-locked-rust-tools-package-v1\n",
                "missing locked rust tools package authorization",
            ),
            ConsumeRustToolsGlob => (
                "slug-locked-rust-tools-glob-v1\n",
                "missing locked rust tools glob authorization",
            ),
            ConsumeRustToolsLibraries => (
                "slug-locked-rust-tools-libraries-v1\n",
                "missing locked rust tools libraries authorization",
            ),
            ConsumeRustToolsTargets => (
                "slug-locked-rust-tools-targets-v1\n",
                "missing locked rust tools targets authorization",
            ),
            ConsumeCompilerInputs => (
                "slug-locked-compiler-inputs-v1\n",
                "missing locked compiler inputs authorization",
            ),
            ConsumeCompilerProbe => (
                "slug-locked-compiler-probe-v1\n",
                "missing locked compiler probe authorization",
            ),
            ConsumeCompilerTools => (
                "slug-locked-compiler-tools-v1\n",
                "missing locked compiler tools authorization",
            ),
            ConsumeCompilerTemplates => (
                "slug-locked-compiler-templates-v1\n",
                "missing locked compiler templates authorization",
            ),
        };
        let body = bytes.strip_prefix(prefix.as_bytes()).context(reason)?;
        let body = if matches!(
            goal,
            ConsumeCompilerProbe | ConsumeCompilerTools | ConsumeCompilerTemplates
        ) {
            compiler_probe::authorize(body, environment)?
        } else {
            body
        };
        Self::parse_locked_pair(body, expected)
    }

    // Only the reviewed rows are shared. Each caller requires its own authority.
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    fn parse_locked_pair(
        body: &'static [u8],
        expected: SelectedToolSourcesPolicy,
    ) -> anyhow::Result<Self> {
        let policy = Self::parse(body)?;
        let [query, generate] = policy.executions.as_slice() else {
            anyhow::bail!("expected only locked Query then Generate");
        };
        query
            .require_first_query(expected)
            .and_then(|()| query.require_crate_site())
            .and_then(|()| generate.require_locked_generate())
            .map_err(anyhow::Error::msg)?;
        Ok(policy)
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn generate_tool_policy() -> Result<SelectedToolSourcesPolicy, &'static str> {
        use SelectedToolRole::*;
        let operands = [(Generator, 0), (Cargo, 21), (Rustc, 23)].map(|(role, argument_index)| {
            SelectedToolOperand {
                role,
                argument_index,
            }
        });
        SelectedToolSourcesPolicy::new(&operands, ElfMetadataPolicy::default())
            .map_err(|_| "generate_tools")
    }

    // Compare the observed checkpoint without returning launch or image-reuse policy.
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn compare_first_query(
        &self,
        observed: &ObservedSelectedExtensionScratchPrefix,
        expected: SelectedToolSourcesPolicy,
    ) -> Result<(), &'static str> {
        self.compare_locked_execute(observed, |row| row.require_first_query(expected))
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn compare_locked_generate(
        &self,
        observed: &ObservedSelectedExtensionScratchPrefix,
    ) -> Result<(), &'static str> {
        self.compare_locked_execute(observed, ExecuteAdmission::require_locked_generate)
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    fn compare_locked_execute(
        &self,
        observed: &ObservedSelectedExtensionScratchPrefix,
        check: impl FnOnce(&ExecuteAdmission) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        let (admission, generator) =
            self.matching_execute(observed)
                .map_err(|error| match error {
                    ExecuteMismatch::Site(_) => "site_mismatch",
                    ExecuteMismatch::Refused(reason) => reason,
                })?;
        check(admission)?;
        let download = generator.download().ok_or("generator_download")?;
        if !observed.download_requests().contains(download.request()) {
            return Err("generator_request");
        }
        Ok(())
    }

    fn matching_execute<'a>(
        &'a self,
        observed: &'a ObservedSelectedExtensionScratchPrefix,
    ) -> Result<(&'a ExecuteAdmission, &'a SelectedScratchBlob), ExecuteMismatch<'a>> {
        use ExecuteMismatch::Refused;

        let prefix = observed.prefix();
        let site = observed.execute_site().ok_or(Refused("missing_site"))?;
        let owner = prefix.owner().unique_name();
        let admission = self.executions.iter().find(|record| {
            &record.site.owner == owner
                && &record.site.label == site.label()
                && &record.site.sha256 == site.source_digest()
                && record.site.start == site.start()
                && record.site.end == site.end()
                && record.site.ordinal == prefix.process_index()
        });
        let admission = admission.ok_or(ExecuteMismatch::Site(site))?;
        let arguments = prefix.process().arguments();
        if arguments.len() != usize::from(admission.argument_count) {
            return Err(Refused("argument_count"));
        }
        if !matches!(&arguments[1], SelectedScratchOperand::Literal(verb)
            if verb.as_str() == admission.verb)
        {
            return Err(Refused("verb"));
        }
        let program = arguments
            .first()
            .and_then(|operand| operand.scratch_path())
            .ok_or(Refused("program_path"))?;
        let generator = prefix
            .entries()
            .iter()
            .find(|entry| entry.path() == program && entry.mode() & 0o111 != 0)
            .and_then(|entry| entry.blob())
            .ok_or(Refused("generator_member"))?;
        let digest: [u8; 32] = generator.download().map_or_else(
            || Sha256::digest(generator.bytes()).into(),
            |download| *download.request().sha256(),
        );
        if digest != admission.generator {
            return Err(Refused("generator_digest"));
        }
        for operand in admission.tools.operands().iter().skip(1) {
            let index = usize::from(operand.argument_index);
            if observed.issued_process_label(index).is_none() {
                if !matches!(
                    arguments.get(index),
                    Some(SelectedScratchOperand::ExternalPath(_))
                ) {
                    return Err(Refused("tool_operand"));
                }
                return Err(Refused("tool_label_witness"));
            }
        }
        Ok((admission, generator))
    }

    fn has_immediate_successor(&self, owner: &CanonicalRepoName, ordinal: usize) -> bool {
        ordinal.checked_add(1).is_some_and(|next| {
            self.executions
                .iter()
                .any(|record| &record.site.owner == owner && record.site.ordinal == next)
        })
    }
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[test]
fn single_query_launch_requires_explicit_authority_and_exactly_one_site() {
    const POLICY: &str = concat!(
        "slug-cquery-admission-v1\n",
        "execute\t@@rules_rust++crate\t@@rules_rust+//:ext.bzl\t",
        "0000000000000000000000000000000000000000000000000000000000000000\t0\t1\t0\t",
        "0000000000000000000000000000000000000000000000000000000000000000\tquery\t12\t9\t11\n",
    );
    let expected = InstalledCqueryAdmission::parse(POLICY.as_bytes())
        .unwrap()
        .executions[0]
        .tools;
    let authorize = |body: &str| {
        let bytes = format!("slug-locked-query-launch-v1\n{body}")
            .leak()
            .as_bytes();
        InstalledCqueryAdmission::parse_single_query_launch(bytes, expected)
    };
    assert!(
        InstalledCqueryAdmission::parse_single_query_launch(POLICY.as_bytes(), expected).is_err()
    );
    assert!(authorize(POLICY).is_ok());
    let (header, row) = POLICY.split_once('\n').unwrap();
    assert!(authorize(header).is_err());
    for changed in [
        row.replace("\t9\t11", "\t11\t9"),
        row.replace("\tquery\t", "\tgenerate\t"),
        row.replace("\t1\t0\t", "\t1\t2\t"),
        row.replace("@@rules_rust++crate", "@@other+ext"),
    ] {
        assert!(authorize(&format!("{POLICY}{changed}")).is_err());
    }
    assert!(authorize(&POLICY.replace("\t9\t11", "\t11\t9")).is_err());
    assert!(authorize(&POLICY.replace("\tquery\t", "\tgenerate\t")).is_err());
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn locked_pair_rows() -> (String, String) {
    const SITE: &str = concat!(
        "execute\t@@rules_rust++crate\t@@rules_rust+//crate_universe/private:common_utils.bzl\t",
        "5f1d1693df24dca62b6471927dda84b95dd8e8908d7eea24d6e2402185790eb4\t1875\t1876\t",
    );
    const GENERATOR: &str = "482b82fc521cf3bbc5b4b3946198c0f273608ee63f1691c54c2e7efc3bece656";
    let query = format!("{SITE}0\t{GENERATOR}\tquery\t12\t9\t11\n");
    let generate = format!("{SITE}1\t{GENERATOR}\tgenerate\t24\t21\t23\n");
    (query, generate)
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[test]
fn locked_pair_launch_requires_its_own_envelope_and_both_pins() {
    const LAUNCH: &str = "slug-locked-pair-launch-v1\n";
    let (query, generate) = locked_pair_rows();
    let bytes = |header: &str, rows: &str| -> &'static [u8] {
        format!("{header}slug-cquery-admission-v1\n{rows}")
            .leak()
            .as_bytes()
    };
    let rows = format!("{query}{generate}");
    let expected = InstalledCqueryAdmission::parse(bytes("", &rows))
        .unwrap()
        .executions[0]
        .tools;
    let launch = bytes(LAUNCH, &rows);
    let owner = bytes("slug-locked-owner-v1\n", &rows);
    let (environment, probe) = compiler_probe::fixture();
    let tools = probe.replace("compiler-probe-v1", "compiler-tools-v1");
    let templates = probe.replace("compiler-probe-v1", "compiler-templates-v1");
    use ConfiguredGoal::*;
    let goals = [
        (ObserveReservation, "slug-locked-configured-v1\n"),
        (ConsumeHub, "slug-locked-hub-v1\n"),
        (ConsumeRegistry, "slug-locked-registry-v1\n"),
        (ConsumeHost, "slug-locked-host-v1\n"),
        (ConsumeToolchains, "slug-locked-toolchains-v1\n"),
        (ConsumeBaseRegistry, "slug-locked-base-registry-v1\n"),
        (ConsumeWinSdk, "slug-locked-winsdk-v1\n"),
        (ConsumeCcToolchains, "slug-locked-cc-toolchains-v1\n"),
        (ConsumeShell, "slug-locked-shell-v1\n"),
        (ConsumeApple, "slug-locked-apple-v1\n"),
        (ConsumeProtoJava, "slug-locked-proto-java-v1\n"),
        (ConsumeJavaProxy, "slug-locked-java-proxy-v1\n"),
        (ConsumeLocalJdk, "slug-locked-local-jdk-v1\n"),
        (ConsumeRemoteJdks, "slug-locked-remote-jdks-v1\n"),
        (ConsumePython, "slug-locked-python-v1\n"),
        (ConsumePythonHub, "slug-locked-python-hub-v1\n"),
        (ConsumeUv, "slug-locked-uv-v1\n"),
        (ConsumeKotlin, "slug-locked-kotlin-v1\n"),
        (
            ConsumeKotlinCapabilities,
            "slug-locked-kotlin-capabilities-v1\n",
        ),
        (ConsumeSwift, "slug-locked-swift-v1\n"),
        (ConsumeSwiftLocal, "slug-locked-swift-local-v1\n"),
        (
            ConsumePlatformMetadata,
            "slug-locked-platform-metadata-v1\n",
        ),
        (
            ConsumeMetadataProviders,
            "slug-locked-metadata-providers-v1\n",
        ),
        (ConsumePythonConfig, "slug-locked-python-config-v1\n"),
        (ConsumePythonPaths, "slug-locked-python-paths-v1\n"),
        (ConsumeToolchainPair, "slug-locked-toolchain-pair-v1\n"),
        (ConsumeRustcArchive, "slug-locked-rustc-archive-v1\n"),
        (
            ConsumeRustToolsArchives,
            "slug-locked-rust-tools-archives-v1\n",
        ),
        (ConsumeRustToolsFiles, "slug-locked-rust-tools-files-v1\n"),
        (
            ConsumeRustToolsGeneration,
            "slug-locked-rust-tools-generation-v1\n",
        ),
        (
            ConsumeRustToolsPackage,
            "slug-locked-rust-tools-package-v1\n",
        ),
        (ConsumeRustToolsGlob, "slug-locked-rust-tools-glob-v1\n"),
        (
            ConsumeRustToolsLibraries,
            "slug-locked-rust-tools-libraries-v1\n",
        ),
        (
            ConsumeRustToolsTargets,
            "slug-locked-rust-tools-targets-v1\n",
        ),
        (ConsumeCompilerInputs, "slug-locked-compiler-inputs-v1\n"),
        (ConsumeCompilerProbe, probe.as_str()),
        (ConsumeCompilerTools, tools.as_str()),
        (ConsumeCompilerTemplates, templates.as_str()),
    ];
    // The parser borrows static bytes. Allocate each positive input once
    // even though every other admission must reject it.
    let inputs = goals.map(|(goal, header)| (goal, header, bytes(header, &rows)));
    for (goal, header, valid) in inputs {
        let parse = |input| {
            InstalledCqueryAdmission::parse_locked_configured(input, expected, goal, &environment)
        };
        for (other, _, input) in inputs {
            assert_eq!(parse(input).is_ok(), goal == other);
        }
        assert!(InstalledCqueryAdmission::parse_locked_owner(valid, expected).is_err());
        assert!(InstalledCqueryAdmission::parse_locked_pair_launch(valid, expected).is_err());
        assert!(InstalledCqueryAdmission::parse_query_handoff(valid, expected).is_err());
        assert!(InstalledCqueryAdmission::parse(valid).is_err());
        for invalid in [
            owner,
            launch,
            bytes(&header.replace('\n', "\r\n"), &rows),
            bytes(header, &query),
            bytes(header, &format!("{generate}{query}")),
        ] {
            assert!(parse(invalid).is_err());
        }
    }
    assert!(InstalledCqueryAdmission::parse_locked_owner(owner, expected).is_ok());
    assert!(InstalledCqueryAdmission::parse_locked_owner(launch, expected).is_err());
    assert!(InstalledCqueryAdmission::parse_locked_pair_launch(owner, expected).is_err());
    assert!(InstalledCqueryAdmission::parse_query_handoff(owner, expected).is_err());
    assert!(InstalledCqueryAdmission::parse(owner).is_err());
    assert!(InstalledCqueryAdmission::parse_locked_pair_launch(launch, expected).is_ok());
    assert!(InstalledCqueryAdmission::parse(launch).is_err());
    assert!(InstalledCqueryAdmission::parse_query_handoff(launch, expected).is_err());
    assert!(
        InstalledCqueryAdmission::parse_single_query_launch(bytes(LAUNCH, &query), expected)
            .is_err()
    );
    for invalid in [
        bytes("", &rows),
        bytes("slug-locked-query-handoff-v1\n", &rows),
        bytes("slug-locked-query-launch-v1\n", &rows),
        bytes("slug-locked-pair-launch-v1\r\n", &rows),
        bytes(LAUNCH, &query),
        bytes(LAUNCH, &rows.replace("482b82fc", "482b82fd")),
        bytes(LAUNCH, &rows.replace("\t21\t23", "\t23\t21")),
    ] {
        assert!(InstalledCqueryAdmission::parse_locked_pair_launch(invalid, expected).is_err());
        assert!(InstalledCqueryAdmission::parse_locked_owner(invalid, expected).is_err());
    }
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[test]
fn query_handoff_requires_two_ordered_reviewed_sites_and_separate_authority() {
    const HEADER: &str = "slug-cquery-admission-v1\nfile\t/etc/ld.so.cache\n";
    const HANDOFF: &str = "slug-locked-query-handoff-v1\n";
    let (query, generate) = locked_pair_rows();
    let body = format!("{HEADER}{query}{generate}").leak().as_bytes();
    let comparison = InstalledCqueryAdmission::parse(body).unwrap();
    let expected = comparison.executions[0].tools;
    let parse = |envelope: &str, rows: &str| {
        let bytes = format!("{envelope}{HEADER}{rows}").leak().as_bytes();
        InstalledCqueryAdmission::parse_query_handoff(bytes, expected)
    };
    let rows = format!("{query}{generate}");
    let policy = parse(HANDOFF, &rows).unwrap();
    assert_eq!(policy.sources.len(), 1);
    let owner = &policy.executions[0].site.owner;
    assert!(policy.has_immediate_successor(owner, 0));
    assert!(!policy.has_immediate_successor(owner, 1));
    assert!(parse("", &rows).is_err());
    assert!(parse("slug-locked-query-launch-v1\n", &rows).is_err());
    assert!(parse(HANDOFF, &query).is_err());
    assert!(parse(HANDOFF, &format!("{generate}{query}")).is_err());
    let extra = generate.replace("\t1876\t1\t", "\t1876\t3\t");
    assert!(parse(HANDOFF, &format!("{rows}{extra}")).is_err());
    for changed in [
        rows.replace("\t9\t11", "\t11\t9"),
        rows.replace("\t21\t23", "\t23\t21"),
        rows.replace("\t21\t23", "\t21\t-"),
        rows.replace("\tgenerate\t", "\tquery\t"),
        rows.replace("\t24\t", "\t25\t"),
        rows.replace("\t1876\t1\t", "\t1876\t2\t"),
        rows.replace("@@rules_rust++crate", "@@other+ext"),
        rows.replace("common_utils.bzl", "other.bzl"),
        rows.replace("5f1d1693", "5f1d1694"),
        rows.replace("1875\t1876", "1876\t1877"),
        rows.replace("482b82fc", "482b82fd"),
        format!("{query}{}", generate.replace("482b82fc", "482b82fd")),
    ] {
        assert_ne!(changed, rows);
        assert!(parse(HANDOFF, &changed).is_err(), "{changed}");
    }
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[test]
fn first_query_requires_the_original_ordinal_command_and_tool_roles() {
    let row = |ordinal, verb, count, cargo, rustc| {
        let digest = "0000000000000000000000000000000000000000000000000000000000000000";
        let mut fields = [
            "@@rules_rust++crate",
            "@@rules_rust+//:ext.bzl",
            digest,
            "0",
            "1",
            ordinal,
            digest,
            verb,
            count,
            cargo,
            rustc,
        ]
        .into_iter();
        ExecuteAdmission::parse(&mut || fields.next().context("missing field")).unwrap()
    };
    let query = row("0", "query", "12", "9", "11");
    let expected = query.tools;
    assert_eq!(query.require_first_query(expected), Ok(()));
    for other in [
        row("1", "query", "12", "9", "11"),
        row("0", "generate", "12", "9", "11"),
        row("0", "query", "13", "9", "11"),
    ] {
        assert_eq!(other.require_first_query(expected), Err("first_query"));
    }
    for other in [
        row("0", "query", "12", "11", "9"),
        row("0", "query", "12", "9", "-"),
    ] {
        assert_eq!(other.require_first_query(expected), Err("query_tools"));
    }
}

#[test]
fn tool_image_reuse_requires_the_next_admitted_execute_of_the_same_owner() {
    let admission = InstalledCqueryAdmission::parse(
        concat!(
            "slug-cquery-admission-v1\n",
            "execute\t@@rules_rust++crate\t@@rules_rust+//:ext.bzl\t",
            "0000000000000000000000000000000000000000000000000000000000000000\t0\t1\t1\t",
            "0000000000000000000000000000000000000000000000000000000000000000\tgenerate\t2\t-\t-\n",
            "execute\t@@other+ext\t@@other+//:ext.bzl\t",
            "0000000000000000000000000000000000000000000000000000000000000000\t0\t1\t2\t",
            "0000000000000000000000000000000000000000000000000000000000000000\tgenerate\t2\t-\t-\n",
            "execute\t@@rules_rust++crate\t@@rules_rust+//:ext.bzl\t",
            "0000000000000000000000000000000000000000000000000000000000000000\t0\t1\t3\t",
            "0000000000000000000000000000000000000000000000000000000000000000\tgenerate\t2\t-\t-\n",
        )
        .as_bytes(),
    )
    .unwrap();
    let owner = CanonicalRepoName::parse("@@rules_rust++crate").unwrap();
    assert!(admission.has_immediate_successor(&owner, 0));
    assert!(!admission.has_immediate_successor(&owner, 1));
    assert!(admission.has_immediate_successor(&owner, 2));
    assert!(!admission.has_immediate_successor(&owner, 3));
}

impl ExecuteAdmission {
    // Both calls go through the same rules_rust 0.73.0 execute() and cargo-bazel
    // download. Moving both rows together must still fail before Query dispatch.
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    fn require_crate_site(&self) -> Result<(), &'static str> {
        const SOURCE: &str = "5f1d1693df24dca62b6471927dda84b95dd8e8908d7eea24d6e2402185790eb4";
        const GENERATOR: &str = "482b82fc521cf3bbc5b4b3946198c0f273608ee63f1691c54c2e7efc3bece656";
        let site = &self.site;
        if site.owner.as_str() != "rules_rust++crate"
            || site.label
                != CanonicalLabel::parse("@@rules_rust+//crate_universe/private:common_utils.bzl")
                    .unwrap()
            || site.sha256 != sha256(SOURCE).unwrap()
            || (site.start, site.end) != (1875, 1876)
        {
            return Err("site_mismatch");
        }
        if self.generator != sha256(GENERATOR).unwrap() {
            return Err("generator_digest");
        }
        Ok(())
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    fn require_locked_generate(&self) -> Result<(), &'static str> {
        self.require_crate_site()?;
        if self.site.ordinal != 1 || self.verb != "generate" || self.argument_count != 24 {
            return Err("locked_generate");
        }
        if self.tools != InstalledCqueryAdmission::generate_tool_policy()? {
            return Err("generate_tools");
        }
        Ok(())
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    fn require_first_query(&self, expected: SelectedToolSourcesPolicy) -> Result<(), &'static str> {
        if self.site.ordinal != 0 || self.verb != "query" || self.argument_count != 12 {
            return Err("first_query");
        }
        if self.tools.operands() != expected.operands() {
            return Err("query_tools");
        }
        Ok(())
    }

    fn parse(field: &mut impl FnMut() -> anyhow::Result<&'static str>) -> anyhow::Result<Self> {
        let site = ExecuteSite {
            owner: CanonicalRepoName::parse(field()?).map_err(anyhow::Error::msg)?,
            label: CanonicalLabel::parse(field()?).map_err(anyhow::Error::msg)?,
            sha256: sha256(field()?)?,
            start: field()?.parse()?,
            end: field()?.parse()?,
            ordinal: field()?.parse()?,
        };
        ensure!(
            !site.owner.is_root()
                && site.start.checked_add(1) == Some(site.end)
                && site.ordinal < MAX_SELECTED_SCRATCH_PROCESSES,
            "invalid installed Execute site"
        );
        let generator = sha256(field()?)?;
        let verb = field()?;
        let argument_count = field()?.parse::<u16>()?;
        ensure!(
            argument_count >= 2,
            "invalid installed Execute argument count"
        );
        let mut operands = [SelectedToolOperand {
            role: SelectedToolRole::Generator,
            argument_index: 0,
        }; 3];
        let mut len = 1;
        for role in [SelectedToolRole::Cargo, SelectedToolRole::Rustc] {
            let argument = field()?;
            if argument != "-" {
                let argument_index = argument.parse::<u16>()?;
                ensure!(
                    (2..argument_count).contains(&argument_index),
                    "installed tool index is outside the admitted command"
                );
                operands[len] = SelectedToolOperand {
                    role,
                    argument_index,
                };
                len += 1;
            }
        }
        let tools = SelectedToolSourcesPolicy::new(&operands[..len], ElfMetadataPolicy::default())?;
        Ok(Self {
            site,
            generator,
            verb,
            argument_count,
            tools,
        })
    }
}

fn sha256(text: &str) -> anyhow::Result<[u8; 32]> {
    let mut digest = [0; 32];
    hex::decode_to_slice(text, &mut digest).context("invalid installed SHA-256")?;
    Ok(digest)
}

fn source(kind: &str, path: &'static str) -> anyhow::Result<RuntimeSourceSelectorInput<'static>> {
    use RuntimeSourceSelectorInput as Input;
    ensure!(
        Path::new(path).is_absolute(),
        "expected an absolute runtime source"
    );
    match kind {
        "directory" => Ok(Input::ExplicitHostDirectory { anchor: path }),
        "file" => Ok(Input::ExplicitHostFile { path }),
        "alias" => Ok(Input::ExplicitHostAlias { path }),
        "missing" => Ok(Input::ExplicitHostMissing { path }),
        _ => anyhow::bail!("unknown installed runtime source kind"),
    }
}
