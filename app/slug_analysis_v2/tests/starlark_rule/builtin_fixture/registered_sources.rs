//! Caller-provided local source topology for registered builtin toolchains.
//! Original/generated bodies execute normally; this is neither generator
//! execution nor a claim about generated-repository canonical identities.
use std::fs;
use std::path::Path;

#[path = "registered_sources/members.rs"]
mod members;

#[path = "registered_sources/inputs.rs"]
pub(super) mod inputs;
pub(super) use inputs::EXTRA_MODULES;
pub(super) use inputs::module_dependencies;

pub(super) fn prepare(name: &str, directory: &Path) {
    for &(repo, relative, source) in members::SOURCES {
        if repo == name {
            let path = directory.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            super::write_if_missing(&path, source);
        }
    }
}

#[cfg(test)]
#[path = "registered_sources/tests.rs"]
mod tests;
