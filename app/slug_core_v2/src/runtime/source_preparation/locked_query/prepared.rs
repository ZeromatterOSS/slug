use std::path::Path;

use slug_bzlmod_v2::SelectedToolRole;
use slug_workspace_v2::PathObservationNamespace;

use super::genuine_root;
use crate::runtime::dice::guest_namespace::PreparedGuestNamespaceViewLease;

pub(super) fn verify(view: &PreparedGuestNamespaceViewLease) -> Result<(), &'static str> {
    let facts = view.facts();
    let tools = facts.profile().tool_sources();
    let captures = view.sources().tools();
    let observed = tools.prefix();
    let expected = genuine_root::inputs_tool_policy()?;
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
    for path in ["Cargo.Bazel.lock", "Cargo.toml", ".cargo/config.toml"] {
        let mut issued = data.requests().requests().zip(data.sources());
        if !issued.any(|(request, source)| {
            let selected = request.selection();
            let file = selected.selected_file();
            selected.image_key().namespace() == PathObservationNamespace::Host
                && selected.recipe().label().package().repo().is_root()
                && file.as_path().strip_prefix(workspace).ok() == Some(Path::new(path))
                && data
                    .member(source)
                    .and_then(|(image, index)| image.entries().get(index))
                    .is_some_and(|entry| entry.path() == file && entry.file_digest().is_some())
        }) {
            return Err("prepared_workspace_data");
        }
    }
    Ok(())
}
