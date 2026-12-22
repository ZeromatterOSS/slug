use std::path::Path;

use slug_bzlmod_v2::SelectedToolRole;
use slug_workspace_v2::FileContentDigest;
use slug_workspace_v2::PathObservationNamespace;

use super::genuine_root;
use crate::runtime::dice::guest_namespace::PreparedGuestNamespaceViewLease;

pub(in crate::runtime::dice) fn verify(
    view: &PreparedGuestNamespaceViewLease,
) -> Result<[FileContentDigest; 3], &'static str> {
    let facts = view.facts();
    let tools = facts.profile().tool_sources();
    let captures = view.sources().tools();
    let observed = tools.prefix();
    let generate = observed.prefix().process_index() == 1;
    let expected = match observed.prefix().process_index() {
        0 => genuine_root::inputs_tool_policy()?,
        1 => super::InstalledCqueryAdmission::generate_tool_policy()?,
        _ => return Err("prepared_ordinal"),
    };
    if !view.is_valid()
        || tools.policy() != expected
        || tools.sources().len() != expected.operands().len()
    {
        return Err("prepared_tool_policy");
    }
    // Preparation already requires parsed ELF and certifies the guest nodes.
    // Check the role-specific captures even when Cargo and Rustc share an image.
    for (slot, (tool, operand)) in tools.sources().zip(expected.operands()).enumerate() {
        if tool.operand() != *operand {
            return Err("prepared_tool_role");
        }
        if operand.role == SelectedToolRole::Generator {
            let download = tool
                .scratch_result()
                .and_then(|result| result.request().blob().download())
                .ok_or("prepared_generator_download")?;
            if download.request().sha256() != tool.metadata().digest().sha256() {
                return Err("prepared_generator_digest");
            }
            continue;
        }
        let issued = observed
            .issued_process_label(usize::from(operand.argument_index))
            .ok_or("prepared_tool_input")?;
        let elf = tool.label_metadata().ok_or("prepared_tool_metadata")?;
        if tool.label_selection() != Some(issued)
            || elf.file() != issued.selected_file()
            || !elf.image().matches_key(issued.image_key())
            || captures.with_image_root(slot, |_, image| image == elf.image()) != Some(true)
        {
            return Err("prepared_tool_image");
        }
        if operand.role == SelectedToolRole::Cargo {
            let mut markers = observed
                .label_sources()
                .iter()
                .filter(|label| {
                    let recipe = label.selection().recipe();
                    recipe.label() == issued.recipe().label() && recipe.transforms().is_empty()
                })
                .peekable();
            if markers.peek().is_none() || markers.any(|label| label.is_process_input()) {
                return Err("prepared_tool_marker");
            }
        }
    }

    let workspace = observed.prefix().workspace().as_path();
    let data = facts.data_sources().ok_or("prepared_label_data")?;
    let digest = |path: &str| {
        let mut issued = data.requests().requests().zip(data.sources());
        issued
            .find_map(|(request, source)| {
                let selected = request.selection();
                let file = selected.selected_file();
                if selected.image_key().namespace() != PathObservationNamespace::Host
                    || !selected.recipe().label().package().repo().is_root()
                    || file.as_path().strip_prefix(workspace).ok() != Some(Path::new(path))
                {
                    return None;
                }
                let (image, index) = data.member(source)?;
                let entry = image.entries().get(index)?;
                (entry.path() == file)
                    .then(|| entry.file_digest())
                    .flatten()
            })
            .ok_or("prepared_workspace_data")
    };
    if generate {
        digest("Cargo.lock")?;
    }
    Ok([
        digest("Cargo.Bazel.lock")?,
        digest("Cargo.toml")?,
        digest(".cargo/config.toml")?,
    ])
}
