//! Worker-side operations on the declared inputs and outputs of a REAPI action.
#![cfg_attr(not(test), no_std)]
#![cfg_attr(not(test), no_main)]

const MAX_PATH_BYTES: usize = 4096;
const MAX_COMPONENTS: usize = 256;
const MAX_COMPONENT_BYTES: usize = 255;

type WorkerResult<T> = Result<T, &'static str>;

#[derive(Debug)]
struct RelativeTarget<'a> {
    ascents: usize,
    suffix: &'a str,
}

impl RelativeTarget<'_> {
    fn write_nul_terminated(&self, buffer: &mut [u8; MAX_PATH_BYTES]) -> usize {
        let prefix = self.ascents * 3;
        for component in buffer[..prefix].chunks_exact_mut(3) {
            component.copy_from_slice(b"../");
        }
        let count = prefix + self.suffix.len();
        buffer[prefix..count].copy_from_slice(self.suffix.as_bytes());
        buffer[count] = 0;
        count
    }
}

#[derive(Debug)]
struct ArtifactSymlink<'a> {
    input: &'a str,
    output: &'a str,
    relative_target: RelativeTarget<'a>,
    require_executable: bool,
}

fn path_depth(path: &str) -> WorkerResult<usize> {
    if path.len() >= MAX_PATH_BYTES {
        return Err("worker path exceeds its byte bound");
    }
    let mut depth = 0;
    for component in path.split('/') {
        if component.is_empty()
            || component.len() > MAX_COMPONENT_BYTES
            || matches!(component, "." | "..")
            || component.contains(['\\', '\0'])
        {
            return Err("worker paths must be canonical and relative");
        }
        depth += 1;
        if depth > MAX_COMPONENTS {
            return Err("worker path exceeds its component bound");
        }
    }
    Ok(depth)
}

fn relative_target<'a>(input: &'a str, output: &str) -> WorkerResult<RelativeTarget<'a>> {
    let input_depth = path_depth(input)?;
    let output_depth = path_depth(output)?;
    let common = input
        .split('/')
        .zip(output.split('/'))
        .take_while(|(input, output)| input == output)
        .count();
    if common == input_depth.min(output_depth) {
        return Err("artifact symlink input and output overlap");
    }

    let ascents = output_depth - 1 - common;
    let suffix = input
        .splitn(common + 1, '/')
        .nth(common)
        .ok_or("artifact symlink input lacks a relative suffix")?;
    if 3 * ascents + suffix.len() >= MAX_PATH_BYTES {
        return Err("relative link target exceeds its byte bound");
    }
    Ok(RelativeTarget { ascents, suffix })
}

impl<'a> ArtifactSymlink<'a> {
    fn parse(args: &[&'a str]) -> WorkerResult<Self> {
        let ["artifact-symlink", input, output, policy] = args else {
            return Err("expected artifact-symlink INPUT OUTPUT plain|executable");
        };
        let require_executable = match *policy {
            "plain" => false,
            "executable" => true,
            _ => return Err("unknown artifact symlink executable policy"),
        };
        Ok(Self {
            input,
            output,
            relative_target: relative_target(input, output)?,
            require_executable,
        })
    }
}

#[cfg(not(test))]
mod linux {
    use core::arch::asm;
    use core::arch::global_asm;
    use core::ffi::CStr;
    use core::mem::MaybeUninit;
    use core::panic::PanicInfo;
    use core::slice;
    use core::str;

    use super::ArtifactSymlink;
    use super::MAX_COMPONENT_BYTES;
    use super::MAX_PATH_BYTES;
    use super::WorkerResult;

    // Linux x86_64 UAPI: asm/unistd_64.h, asm-generic/fcntl.h and linux/stat.h.
    const SYS_WRITE: usize = 1;
    const SYS_CLOSE: usize = 3;
    const SYS_EXIT_GROUP: usize = 231;
    const SYS_OPENAT: usize = 257;
    const SYS_SYMLINKAT: usize = 266;
    const SYS_STATX: usize = 332;
    const AT_FDCWD: usize = -100isize as usize;
    const AT_EMPTY_PATH: usize = 0x1000;
    const AT_SYMLINK_NOFOLLOW: usize = 0x100;
    const O_CLOEXEC: usize = 0o2000000;
    const O_PATH: usize = 0o10000000;
    const O_DIRECTORY: usize = 0o200000;
    const O_NOFOLLOW: usize = 0o400000;
    const OPEN_PATH: usize = O_PATH | O_NOFOLLOW | O_CLOEXEC;
    const STATX_TYPE_MODE: usize = 0x3;
    const S_IFMT: u16 = 0o170000;
    const S_IFREG: u16 = 0o100000;
    const S_IXUSR: u16 = 0o100;

    // Only the statx mask and mode are read. The kernel writes the complete
    // 256-byte structure on success.
    #[repr(C, align(8))]
    struct Statx {
        mask: u32,
        before_mode: [u8; 24],
        mode: u16,
        remainder: [u8; 226],
    }
    const _: () = assert!(core::mem::size_of::<Statx>() == 256);
    const _: () = assert!(core::mem::offset_of!(Statx, mode) == 28);

    global_asm!(
        ".text",
        ".global _start",
        ".type _start,@function",
        "_start:",
        "mov rdi, rsp",
        "and rsp, -16",
        "call {entry}",
        ".size _start, .-_start",
        entry = sym entry,
    );

    unsafe fn syscall(number: usize, a: usize, b: usize, c: usize, d: usize, e: usize) -> isize {
        let result;
        // SAFETY: Callers supply live pointers and descriptors for the exact
        // Linux syscall. The instruction may access memory through those pointers.
        unsafe {
            asm!(
                "syscall",
                inlateout("rax") number as isize => result,
                in("rdi") a, in("rsi") b, in("rdx") c, in("r10") d, in("r8") e,
                lateout("rcx") _, lateout("r11") _,
                options(nostack),
            );
        }
        result
    }

    struct Fd(usize);

    impl Drop for Fd {
        fn drop(&mut self) {
            // SAFETY: Fd uniquely owns a successful openat result.
            unsafe { syscall(SYS_CLOSE, self.0, 0, 0, 0, 0) };
        }
    }

    fn open_at(parent: usize, name: &CStr, flags: usize) -> WorkerResult<Fd> {
        // SAFETY: name is a live terminated string. No create flag is admitted.
        let fd = unsafe { syscall(SYS_OPENAT, parent, name.as_ptr() as usize, flags, 0, 0) };
        if fd < 0 {
            return Err("could not open a declared worker path without following a link");
        }
        Ok(Fd(fd as usize))
    }

    fn component_name<'a>(
        component: &str,
        buffer: &'a mut [u8; MAX_COMPONENT_BYTES + 1],
    ) -> WorkerResult<&'a CStr> {
        let bytes = buffer
            .get_mut(..=component.len())
            .ok_or("worker component exceeds its byte bound")?;
        bytes[..component.len()].copy_from_slice(component.as_bytes());
        bytes[component.len()] = 0;
        CStr::from_bytes_with_nul(bytes).map_err(|_| "invalid worker component")
    }

    fn open_parent(path: &str) -> WorkerResult<(Fd, &str)> {
        let mut directory = open_at(AT_FDCWD, c".", OPEN_PATH | O_DIRECTORY)?;
        let mut components = path.split('/');
        let leaf = components.next_back().ok_or("worker path has no leaf")?;
        let mut name = [0; MAX_COMPONENT_BYTES + 1];
        for component in components {
            // O_DIRECTORY with O_NOFOLLOW rejects a symlink at every step.
            directory = open_at(
                directory.0,
                component_name(component, &mut name)?,
                OPEN_PATH | O_DIRECTORY,
            )?;
        }
        Ok((directory, leaf))
    }

    fn target_mode(file: &Fd) -> WorkerResult<u16> {
        let mut facts = MaybeUninit::<Statx>::uninit();
        // SAFETY: AT_EMPTY_PATH selects the pinned object itself. facts has
        // room for the full kernel statx structure and lives through the call.
        let result = unsafe {
            syscall(
                SYS_STATX,
                file.0,
                c"".as_ptr() as usize,
                AT_EMPTY_PATH | AT_SYMLINK_NOFOLLOW,
                STATX_TYPE_MODE,
                facts.as_mut_ptr() as usize,
            )
        };
        if result < 0 {
            return Err("could not read the staged artifact target mode");
        }
        // SAFETY: successful statx initializes the mask and reported fields.
        let facts = facts.as_ptr();
        let mask = unsafe { core::ptr::addr_of!((*facts).mask).read() };
        if mask & STATX_TYPE_MODE as u32 != STATX_TYPE_MODE as u32 {
            return Err("staged artifact target mode is unavailable");
        }
        Ok(unsafe { core::ptr::addr_of!((*facts).mode).read() })
    }

    fn execute(alias: ArtifactSymlink<'_>) -> WorkerResult<()> {
        let mut name = [0; MAX_COMPONENT_BYTES + 1];
        let (input_parent, input_name) = open_parent(alias.input)?;
        let input = open_at(
            input_parent.0,
            component_name(input_name, &mut name)?,
            OPEN_PATH,
        )?;
        let mode = target_mode(&input)?;
        if mode & S_IFMT != S_IFREG {
            return Err("artifact symlink target must be a regular file");
        }
        if alias.require_executable && mode & S_IXUSR == 0 {
            return Err("artifact symlink target lacks owner execute permission");
        }

        let (output_parent, output_name) = open_parent(alias.output)?;
        let output_name = component_name(output_name, &mut name)?;
        let mut target = [0; MAX_PATH_BYTES];
        alias.relative_target.write_nul_terminated(&mut target);
        // SAFETY: Both names are live terminated strings. The output syscall
        // uses the pinned parent and never replaces an existing entry.
        let result = unsafe {
            syscall(
                SYS_SYMLINKAT,
                target.as_ptr() as usize,
                output_parent.0,
                output_name.as_ptr() as usize,
                0,
                0,
            )
        };
        if result < 0 {
            return Err("could not create the declared artifact symlink");
        }
        Ok(())
    }

    unsafe fn argument(pointer: *const u8) -> WorkerResult<&'static str> {
        if pointer.is_null() {
            return Err("missing worker argument");
        }
        for length in 0..MAX_PATH_BYTES {
            // SAFETY: Kernel argv points to terminated strings for this process.
            // The scan stops at a terminator and never advances beyond it.
            if unsafe { pointer.add(length).read() } == 0 {
                let bytes = unsafe { slice::from_raw_parts(pointer, length) };
                return str::from_utf8(bytes).map_err(|_| "worker arguments must be UTF-8");
            }
        }
        Err("worker argument exceeds its byte bound")
    }

    unsafe fn run(stack: *const usize) -> WorkerResult<()> {
        // SAFETY: _start supplies the initial Linux process stack, which
        // begins with argc and exactly argc initialized argv pointers.
        if unsafe { stack.read() } != 5 {
            return Err("expected artifact-symlink INPUT OUTPUT plain|executable");
        }
        let mut args = [""; 4];
        for (index, arg) in args.iter_mut().enumerate() {
            let pointer = unsafe { stack.add(index + 2).read() } as *const u8;
            *arg = unsafe { argument(pointer)? };
        }
        execute(ArtifactSymlink::parse(&args)?)
    }

    extern "C" fn entry(stack: *const usize) -> ! {
        // SAFETY: only the assembly _start entry calls this function.
        match unsafe { run(stack) } {
            Ok(()) => exit(0),
            Err(message) => fail(message),
        }
    }

    fn fail(message: &str) -> ! {
        for bytes in [
            b"native support worker: ".as_slice(),
            message.as_bytes(),
            b"\n",
        ] {
            // SAFETY: bytes remains live until write returns. Error reporting
            // is best effort and never changes the failure exit status.
            unsafe { syscall(SYS_WRITE, 2, bytes.as_ptr() as usize, bytes.len(), 0, 0) };
        }
        exit(1);
    }

    fn exit(status: usize) -> ! {
        // SAFETY: exit_group consumes only the process status.
        unsafe { syscall(SYS_EXIT_GROUP, status, 0, 0, 0, 0) };
        // An unexpectedly refused exit must never return to the initial stack.
        unsafe { asm!("ud2", options(noreturn, nostack)) }
    }

    #[panic_handler]
    fn panic(_: &PanicInfo<'_>) -> ! {
        fail("internal panic")
    }

    // The pinned GNU core archive retains this reference even when the worker
    // aborts on panic. Any attempted unwind in this binary is fatal.
    #[unsafe(no_mangle)]
    extern "C" fn rust_eh_personality() -> ! {
        exit(1)
    }

    // LLVM may lower core slice operations to these C ABI primitives even
    // without std. Volatile byte accesses prevent recursive lowering to self.
    #[unsafe(no_mangle)]
    unsafe extern "C" fn memcpy(dst: *mut u8, src: *const u8, bytes: usize) -> *mut u8 {
        for offset in 0..bytes {
            unsafe {
                dst.add(offset)
                    .write_volatile(src.add(offset).read_volatile())
            };
        }
        dst
    }

    #[unsafe(no_mangle)]
    unsafe extern "C" fn memmove(dst: *mut u8, src: *const u8, bytes: usize) -> *mut u8 {
        if (dst as usize) <= (src as usize) {
            unsafe { memcpy(dst, src, bytes) };
        } else {
            for offset in (0..bytes).rev() {
                unsafe {
                    dst.add(offset)
                        .write_volatile(src.add(offset).read_volatile())
                };
            }
        }
        dst
    }

    #[unsafe(no_mangle)]
    unsafe extern "C" fn memset(dst: *mut u8, value: i32, bytes: usize) -> *mut u8 {
        for offset in 0..bytes {
            unsafe { dst.add(offset).write_volatile(value as u8) };
        }
        dst
    }

    #[unsafe(no_mangle)]
    unsafe extern "C" fn memcmp(left: *const u8, right: *const u8, bytes: usize) -> i32 {
        for offset in 0..bytes {
            let left = unsafe { left.add(offset).read_volatile() };
            let right = unsafe { right.add(offset).read_volatile() };
            if left != right {
                return i32::from(left) - i32::from(right);
            }
        }
        0
    }

    #[unsafe(no_mangle)]
    unsafe extern "C" fn bcmp(left: *const u8, right: *const u8, bytes: usize) -> i32 {
        unsafe { memcmp(left, right, bytes) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check_target(target: &RelativeTarget<'_>, expected: &str) {
        let mut bytes = [u8::MAX; MAX_PATH_BYTES];
        let count = target.write_nul_terminated(&mut bytes);
        assert_eq!(&bytes[..count], expected.as_bytes());
        assert_eq!(bytes[count], 0);
    }

    #[test]
    fn action_alias_parses_both_policies_and_derives_the_shortest_target() {
        let sibling =
            ArtifactSymlink::parse(&["artifact-symlink", "pkg/input", "pkg/link", "plain"])
                .unwrap();
        assert_eq!(sibling.input, "pkg/input");
        assert_eq!(sibling.output, "pkg/link");
        check_target(&sibling.relative_target, "input");
        assert!(!sibling.require_executable);

        let tool = ArtifactSymlink::parse(&[
            "artifact-symlink",
            "tools/bin/program",
            "bazel-out/target/bin/pkg/link",
            "executable",
        ])
        .unwrap();
        check_target(&tool.relative_target, "../../../../tools/bin/program");
        assert!(tool.require_executable);
        check_target(&relative_target("pkg/input", "link").unwrap(), "pkg/input");
    }

    #[test]
    fn action_alias_rejects_wrong_arity_verb_and_policy() {
        for args in [
            &["artifact-symlink", "file", "link"][..],
            &["artifact-symlink", "file", "link", "plain", "extra"],
            &["symlink", "file", "link", "plain"],
            &["artifact-symlink", "file", "link", "auto"],
        ] {
            assert!(ArtifactSymlink::parse(args).is_err());
        }
    }

    #[test]
    fn action_alias_rejects_noncanonical_paths_and_overlapping_namespaces() {
        for path in [
            "",
            "/absolute",
            "./file",
            "pkg/../file",
            "a//b",
            "a/",
            "a\\b",
            "null\0",
        ] {
            assert!(relative_target(path, "link").is_err());
            assert!(relative_target("file", path).is_err());
        }
        for (input, output) in [
            ("same", "same"),
            ("parent", "parent/link"),
            ("parent/file", "parent"),
        ] {
            assert!(relative_target(input, output).is_err());
        }
    }

    #[test]
    fn action_alias_includes_parent_traversals_in_its_path_bound() {
        let input = "x".repeat(MAX_COMPONENT_BYTES - 1) + "/";
        let input = input.repeat(16) + "x";
        let output = "out/a/b/c/d/e/link";
        assert!(path_depth(&input).is_ok());
        assert!(path_depth(output).is_ok());
        assert_eq!(
            relative_target(&input, output).unwrap_err(),
            "relative link target exceeds its byte bound"
        );
        assert!(path_depth(&"n".repeat(MAX_COMPONENT_BYTES + 1)).is_err());
        assert!(path_depth(&("n/".repeat(MAX_COMPONENTS) + "n")).is_err());
    }
}
