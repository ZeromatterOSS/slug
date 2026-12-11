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
use slug_bzlmod_v2::SelectedScratchOperand;
use slug_bzlmod_v2::SelectedToolOperand;
use slug_bzlmod_v2::SelectedToolRole;
use slug_bzlmod_v2::SelectedToolSourcesPolicy;
use slug_identity_v2::CanonicalLabel;
use slug_identity_v2::CanonicalRepoName;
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
        let refused = |reason: &'static str| {
            NativeDemandSessionError::SelectedExtensionCheckpointRefused {
                ordinal: prefix.process_index(),
                stage: "tool_admission",
                reason: reason.into(),
            }
        };
        let site = observed.execute_site().ok_or_else(|| refused("missing_site"))?;
        let owner = prefix.owner().unique_name();
        let admission = self.executions.iter().find(|record| {
            &record.site.owner == owner
                && &record.site.label == site.label()
                && &record.site.sha256 == site.source_digest()
                && record.site.start == site.start()
                && record.site.end == site.end()
                && record.site.ordinal == prefix.process_index()
        });
        let Some(admission) = admission else {
            return Err(NativeDemandSessionError::Computation(anyhow::anyhow!(
                "unadmitted {owner} Execute {} at {}:{}..{}",
                prefix.process_index(),
                site.label(),
                site.start(),
                site.end(),
            )));
        };
        let arguments = prefix.process().arguments();
        if arguments.len() != usize::from(admission.argument_count) {
            return Err(refused("argument_count"));
        }
        if !matches!(&arguments[1], SelectedScratchOperand::Literal(verb)
            if verb.as_str() == admission.verb)
        {
            return Err(refused("verb"));
        }
        let program = arguments
            .first()
            .and_then(|operand| operand.scratch_path())
            .ok_or_else(|| refused("program_path"))?;
        let generator = prefix
            .entries()
            .iter()
            .find(|entry| entry.path() == program && entry.mode() & 0o111 != 0)
            .and_then(|entry| entry.blob())
            .ok_or_else(|| refused("generator_member"))?;
        let digest: [u8; 32] = generator.download().map_or_else(
            || Sha256::digest(generator.bytes()).into(),
            |download| *download.request().sha256(),
        );
        if digest != admission.generator {
            return Err(refused("generator_digest"));
        }
        for operand in admission.tools.operands().iter().skip(1) {
            let event = arguments
                .get(usize::from(operand.argument_index))
                .and_then(|argument| argument.external_path())
                .ok_or_else(|| refused("tool_operand"))?;
            if !observed.label_sources().iter().any(|source| {
                source.is_process_input() && source.event_index() == event.event_index()
            }) {
                return Err(refused("tool_label_witness"));
            }
        }
        Ok((
            admission.tools,
            self.has_immediate_successor(owner, prefix.process_index()),
        ))
    }

    fn has_immediate_successor(&self, owner: &CanonicalRepoName, ordinal: usize) -> bool {
        ordinal.checked_add(1).is_some_and(|next| {
            self.executions
                .iter()
                .any(|record| &record.site.owner == owner && record.site.ordinal == next)
        })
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
