//! Verified Source replacements stay on the eventual backing. No permission
//! change or writable open of an existing archive inode is required.
use std::io::Write as _;

use super::*;
use crate::runtime::repository_root_io::WriteMode;

pub(super) fn place_capture(
    capture: &Capture,
    io: &RootIo<'_>,
    path: &str,
    mode: u32,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
) -> Result<(), PhysicalRootError> {
    check(scope, active)?;
    // Admit the complete expected file before directory or staging mutation.
    io.admit_file_size(capture.frame().len())?;
    let target = Path::new(path);
    if let Some(parent) = target.parent() {
        io.ensure_directory(parent, 0o755)?;
    }
    let before = match io.lstat(target) {
        Ok(stat) if stat.st_mode & libc::S_IFMT == libc::S_IFREG && stat.st_nlink == 1 => {
            Some(stat)
        }
        Ok(_) => return Err(PhysicalRootError::Snapshot),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    let Some(before) = before else {
        let mut output = io.open_write_regular(target, WriteMode::CreateNew)?;
        write_capture(capture, io, &mut output, mode, scope, active)?;
        drop(output);
        return check(scope, active);
    };
    let (name, mut output) = io
        .stage_regular_replacement(
            target,
            ".slug-source-placement-",
            || check(scope, active),
            PhysicalRootError::from,
        )?
        .ok_or(PhysicalRootError::Resource)?;
    write_capture(capture, io, &mut output, mode, scope, active)?;
    check(scope, active)?;
    if !io.replace_regular(&name, target, &output, &before)? {
        return Err(PhysicalRootError::Snapshot);
    }
    // No writer survives into the final inventory/hash or Source publication.
    drop(output);
    check(scope, active)
}

fn write_capture(
    capture: &Capture,
    io: &RootIo<'_>,
    output: &mut File,
    mode: u32,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
) -> Result<(), PhysicalRootError> {
    let mut hash = Sha256::new();
    capture.read_chunks(scope, active, |chunk| {
        crate::runtime::repository_io::source_service::write_counted(
            output,
            chunk,
            active,
            Some(scope),
        )?;
        hash.update(chunk);
        Ok(())
    })?;
    if <[u8; 32]>::from(hash.finalize()) != capture.digest {
        return Err(PhysicalRootError::Snapshot);
    }
    io.chmod_regular(output, mode)?;
    output.flush()?;
    check(scope, active)
}
