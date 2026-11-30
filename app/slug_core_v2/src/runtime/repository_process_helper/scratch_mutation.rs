//! Namespace changes on the selected scratch mount, performed by PID 1.
use super::*;
use crate::runtime::repository_process_wire::SELECTED_READ_PATH_BYTES;

#[derive(Clone, Copy)]
struct Name<'path> {
    dirfd: u64,
    path: &'path CStr,
}

enum Mutation<'path> {
    Mkdir(Name<'path>, libc::mode_t),
    Remove(Name<'path>, libc::c_int),
    Rename(Name<'path>, Name<'path>, u32),
}

pub(in super::super) fn admit(
    mut entry: trace::ExclusiveEntry<'_>,
    scratch: &Access<'_>,
) -> io::Result<()> {
    let call = entry.call();
    let [a, b, c, d, e, _] = call.args;
    let mut first = [0; SELECTED_READ_PATH_BYTES];
    let mut second = [0; SELECTED_READ_PATH_BYTES];
    let operation = match libc::c_long::from(call.number) {
        libc::SYS_mkdir => Mutation::Mkdir(read_name(&mut entry, 0, AT_CWD, &mut first)?, mode(b)?),
        libc::SYS_mkdirat => Mutation::Mkdir(read_name(&mut entry, 1, a, &mut first)?, mode(c)?),
        libc::SYS_unlink => Mutation::Remove(read_name(&mut entry, 0, AT_CWD, &mut first)?, 0),
        libc::SYS_rmdir => Mutation::Remove(
            read_name(&mut entry, 0, AT_CWD, &mut first)?,
            libc::AT_REMOVEDIR,
        ),
        libc::SYS_unlinkat if c == 0 || c == libc::AT_REMOVEDIR as u64 => {
            Mutation::Remove(read_name(&mut entry, 1, a, &mut first)?, c as libc::c_int)
        }
        libc::SYS_rename => Mutation::Rename(
            read_name(&mut entry, 0, AT_CWD, &mut first)?,
            read_name(&mut entry, 1, AT_CWD, &mut second)?,
            0,
        ),
        libc::SYS_renameat => Mutation::Rename(
            read_name(&mut entry, 1, a, &mut first)?,
            read_name(&mut entry, 3, c, &mut second)?,
            0,
        ),
        libc::SYS_renameat2 if e == 0 || e == libc::RENAME_NOREPLACE as u64 => Mutation::Rename(
            read_name(&mut entry, 1, a, &mut first)?,
            read_name(&mut entry, 3, c, &mut second)?,
            e as u32,
        ),
        _ => return Err(denied()),
    };
    entry.broker_status(|| match scratch.apply(operation) {
        Ok(()) => Ok(Ok(())),
        Err(error) => match error.raw_os_error().map(Errno::from_raw) {
            Some(
                errno @ (Errno::ENOENT
                | Errno::ENOTDIR
                | Errno::EISDIR
                | Errno::EEXIST
                | Errno::ENOTEMPTY
                | Errno::EACCES
                | Errno::EINVAL),
            ) => Ok(Err(errno)),
            _ => Err(error),
        },
    })
}

fn read_name<'path>(
    entry: &mut trace::ExclusiveEntry<'_>,
    arg: usize,
    dirfd: u64,
    buffer: &'path mut [u8],
) -> io::Result<Name<'path>> {
    Ok(Name {
        dirfd,
        path: entry.read_c_string(arg, buffer)?,
    })
}

fn mode(bits: u64) -> io::Result<libc::mode_t> {
    if bits & !0o777 != 0 {
        return Err(denied());
    }
    Ok(bits as libc::mode_t)
}

impl Access<'_> {
    fn apply<'path>(&self, operation: Mutation<'path>) -> io::Result<()> {
        let target = |name: Name<'path>| self.target(name.dirfd, name.path)?.ok_or_else(denied);
        let status = match operation {
            Mutation::Mkdir(name, mode) => {
                let leaf = Leaf::pin(target(name)?)?;
                unsafe { libc::mkdirat(leaf.fd().as_raw_fd(), leaf.name.as_ptr(), mode) }
            }
            Mutation::Remove(name, flags) => {
                let target = target(name)?;
                self.protect(&target)?;
                let leaf = Leaf::pin(target)?;
                leaf.attest(self.device)?;
                unsafe { libc::unlinkat(leaf.fd().as_raw_fd(), leaf.name.as_ptr(), flags) }
            }
            Mutation::Rename(source, destination, flags) => {
                // Validate both spellings before a kernel lookup can return
                // an ordinary error for either operand.
                let from = target(source)?;
                let to = target(destination)?;
                self.protect(&from)?;
                self.protect(&to)?;
                let from = Leaf::pin(from)?;
                let to = Leaf::pin(to)?;
                from.attest(self.device)?;
                match to.attest(self.device) {
                    Ok(()) => {}
                    Err(error) if error.raw_os_error() == Some(libc::ENOENT) => {}
                    Err(error) => return Err(error),
                }
                unsafe {
                    libc::syscall(
                        libc::SYS_renameat2,
                        from.fd().as_raw_fd(),
                        from.name.as_ptr(),
                        to.fd().as_raw_fd(),
                        to.name.as_ptr(),
                        flags,
                    ) as i32
                }
            }
        };
        if status == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    fn protect(&self, target: &Target<'_, '_>) -> io::Result<()> {
        let spelling = target.relative.to_bytes();
        for protected in self
            .plan
            .selected_overlays
            .iter()
            .chain(std::iter::once(&self.plan.cwd))
        {
            let Some(suffix) = protected
                .as_bytes()
                .strip_prefix(target.base)
                .and_then(|suffix| suffix.strip_prefix(b"/"))
            else {
                continue;
            };
            if suffix == spelling
                || suffix
                    .strip_prefix(spelling)
                    .is_some_and(|tail| tail.starts_with(b"/"))
            {
                return Err(denied());
            }
        }
        Ok(())
    }
}

struct Leaf<'anchor, 'path> {
    anchor: &'anchor File,
    parent: Option<File>,
    name: &'path CStr,
}

impl<'anchor, 'path> Leaf<'anchor, 'path> {
    fn pin(target: Target<'anchor, 'path>) -> io::Result<Self> {
        let bytes = target.relative.to_bytes_with_nul();
        let (parent, name) = if let Some(slash) = bytes.iter().rposition(|byte| *byte == b'/') {
            let path = CString::new(&bytes[..slash]).map_err(|_| denied())?;
            let parent = openat2(
                target.anchor,
                path.as_c_str(),
                OpenHow::new()
                    .flags(OFlag::O_PATH | OFlag::O_DIRECTORY | OFlag::O_CLOEXEC)
                    .resolve(RESOLVE),
            )?;
            (
                Some(File::from(parent)),
                CStr::from_bytes_with_nul(&bytes[slash + 1..]).map_err(|_| denied())?,
            )
        } else {
            (None, target.relative)
        };
        Ok(Self {
            anchor: target.anchor,
            parent,
            name,
        })
    }

    fn fd(&self) -> &File {
        self.parent.as_ref().unwrap_or(self.anchor)
    }

    fn attest(&self, device: u64) -> io::Result<()> {
        let file = File::from(openat2(
            self.fd(),
            self.name,
            OpenHow::new()
                .flags(OFlag::O_PATH | OFlag::O_CLOEXEC)
                .resolve(RESOLVE),
        )?);
        let stat = file.metadata()?;
        if stat.dev() != device || !(stat.is_dir() || (stat.is_file() && stat.nlink() == 1)) {
            return Err(denied());
        }
        Ok(())
    }
}
