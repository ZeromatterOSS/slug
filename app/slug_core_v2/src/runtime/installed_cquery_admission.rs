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

    // Compare the observed checkpoint without returning launch or image-reuse policy.
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn compare_first_query(
        &self,
        observed: &ObservedSelectedExtensionScratchPrefix,
        expected: SelectedToolSourcesPolicy,
    ) -> Result<(), &'static str> {
        let (admission, generator) =
            self.matching_execute(observed)
                .map_err(|error| match error {
                    ExecuteMismatch::Site(_) => "site_mismatch",
                    ExecuteMismatch::Refused(reason) => reason,
                })?;
        admission.require_first_query(expected)?;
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
