//! Worker-side operations on the declared inputs and outputs of a REAPI action.
#![cfg_attr(not(test), no_std)]
#![cfg_attr(not(test), no_main)]

mod manifest_stream;
mod repo_mapping;
mod runfiles_metadata;
mod source_manifest;
mod symlink_tree;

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

#[derive(Clone, Copy)]
enum Manifest {
    RepoMapping,
    SourceSymlink,
}

impl Manifest {
    fn output<'a>(self, args: &[&'a str]) -> WorkerResult<&'a str> {
        let output = match (self, args) {
            (Self::RepoMapping, ["repo-mapping-manifest", output])
            | (Self::SourceSymlink, ["source-symlink-manifest", output]) => *output,
            (Self::RepoMapping, _) => return Err("expected repo-mapping-manifest OUTPUT"),
            (Self::SourceSymlink, _) => return Err("expected source-symlink-manifest OUTPUT"),
        };
        path_depth(output)?;
        if output.split('/').next() == self.recipe_path().split('/').next() {
            return Err("manifest output overlaps the reserved worker namespace");
        }
        Ok(output)
    }

    fn recipe_path(self) -> &'static str {
        match self {
            Self::RepoMapping => repo_mapping::RECIPE_PATH,
            Self::SourceSymlink => source_manifest::RECIPE_PATH,
        }
    }

    #[cfg(not(test))]
    fn render(
        self,
        read: impl FnMut(&mut [u8]) -> WorkerResult<usize>,
        write: impl FnMut(&[u8]) -> WorkerResult<()>,
    ) -> WorkerResult<()> {
        match self {
            Self::RepoMapping => repo_mapping::render(read, write),
            Self::SourceSymlink => source_manifest::render(read, write),
        }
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
    use super::Manifest;
    use super::WorkerResult;
    use super::runfiles_metadata;
    use super::symlink_tree;
    use super::symlink_tree::SymlinkTree;

    // Linux x86_64 UAPI: asm/unistd_64.h, asm-generic/fcntl.h and linux/stat.h.
    const SYS_READ: usize = 0;
    const SYS_WRITE: usize = 1;
    const SYS_CLOSE: usize = 3;
    const SYS_LSEEK: usize = 8;
    const SYS_EXIT_GROUP: usize = 231;
    const SYS_OPENAT: usize = 257;
    const SYS_MKDIRAT: usize = 258;
    const SYS_SYMLINKAT: usize = 266;
    const SYS_STATX: usize = 332;
    const AT_FDCWD: usize = -100isize as usize;
    const AT_EMPTY_PATH: usize = 0x1000;
    const AT_SYMLINK_NOFOLLOW: usize = 0x100;
    const O_CLOEXEC: usize = 0o2000000;
    const O_NONBLOCK: usize = 0o4000;
    const O_WRONLY: usize = 1;
    const O_CREAT: usize = 0o100;
    const O_EXCL: usize = 0o200;
    const O_PATH: usize = 0o10000000;
    const O_DIRECTORY: usize = 0o200000;
    const O_NOFOLLOW: usize = 0o400000;
    const OPEN_PATH: usize = O_PATH | O_NOFOLLOW | O_CLOEXEC;
    const STATX_TYPE_MODE: usize = 0x3;
    const STATX_SIZE: usize = 0x200;
    const S_IFMT: u16 = 0o170000;
    const S_IFREG: u16 = 0o100000;
    const S_IFDIR: u16 = 0o040000;
    const S_IXUSR: u16 = 0o100;
    const EINTR: isize = -4;

    // The kernel writes the complete 256-byte statx structure on success.
    #[repr(C, align(8))]
    struct Statx {
        mask: u32,
        before_mode: [u8; 24],
        mode: u16,
        before_size: [u8; 10],
        size: u64,
        remainder: [u8; 208],
    }
    const _: () = assert!(core::mem::size_of::<Statx>() == 256);
    const _: () = assert!(core::mem::offset_of!(Statx, mode) == 28);
    const _: () = assert!(core::mem::offset_of!(Statx, size) == 40);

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
        let root = open_at(AT_FDCWD, c".", OPEN_PATH | O_DIRECTORY)?;
        let (parent, leaf) = open_parent_from(root.0, path)?;
        Ok((parent.unwrap_or(root), leaf))
    }

    fn open_parent_from(root: usize, path: &str) -> WorkerResult<(Option<Fd>, &str)> {
        let mut directory: Option<Fd> = None;
        let mut components = path.split('/');
        let leaf = components.next_back().ok_or("worker path has no leaf")?;
        let mut name = [0; MAX_COMPONENT_BYTES + 1];
        for component in components {
            // O_DIRECTORY with O_NOFOLLOW rejects a symlink at every step.
            directory = Some(open_at(
                directory.as_ref().map_or(root, |parent| parent.0),
                component_name(component, &mut name)?,
                OPEN_PATH | O_DIRECTORY,
            )?);
        }
        Ok((directory, leaf))
    }

    fn target_mode(file: &Fd) -> WorkerResult<u16> {
        Ok(target_stat(file, STATX_TYPE_MODE)?.mode)
    }

    fn target_stat(file: &Fd, requested: usize) -> WorkerResult<Statx> {
        let mut facts = MaybeUninit::<Statx>::uninit();
        // SAFETY: AT_EMPTY_PATH selects the pinned object itself. facts has
        // room for the full kernel statx structure and lives through the call.
        let result = unsafe {
            syscall(
                SYS_STATX,
                file.0,
                c"".as_ptr() as usize,
                AT_EMPTY_PATH | AT_SYMLINK_NOFOLLOW,
                requested,
                facts.as_mut_ptr() as usize,
            )
        };
        if result < 0 {
            return Err("could not read the staged worker input metadata");
        }
        // SAFETY: statx has copied the complete initialized UAPI structure.
        let facts = unsafe { facts.assume_init() };
        if facts.mask as usize & requested != requested {
            return Err("required staged worker input metadata is unavailable");
        }
        Ok(facts)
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

    fn read_recipe(file: &Fd, bytes: &mut [u8]) -> WorkerResult<usize> {
        loop {
            // SAFETY: the file is pinned and bytes is a live writable buffer.
            let count = unsafe {
                syscall(
                    SYS_READ,
                    file.0,
                    bytes.as_mut_ptr() as usize,
                    bytes.len(),
                    0,
                    0,
                )
            };
            match count {
                EINTR => continue,
                ..0 => return Err("could not read native support manifest recipe"),
                count => return Ok(count as usize),
            }
        }
    }

    fn open_recipe(path: &str) -> WorkerResult<Fd> {
        let (parent, leaf) = open_parent(path)?;
        let mut name = [0; MAX_COMPONENT_BYTES + 1];
        let recipe = open_at(
            parent.0,
            component_name(leaf, &mut name)?,
            O_NOFOLLOW | O_CLOEXEC | O_NONBLOCK,
        )?;
        if target_mode(&recipe)? & S_IFMT != S_IFREG {
            return Err("native support recipe must be a regular file");
        }
        Ok(recipe)
    }

    fn rewind_recipe(recipe: &Fd) -> WorkerResult<()> {
        // SAFETY: lseek receives a live regular file and SEEK_SET at offset 0.
        if unsafe { syscall(SYS_LSEEK, recipe.0, 0, 0, 0, 0) } != 0 {
            return Err("could not rewind native support recipe");
        }
        Ok(())
    }

    fn write_manifest(file: &Fd, mut bytes: &[u8]) -> WorkerResult<()> {
        while !bytes.is_empty() {
            // SAFETY: the file is pinned and bytes stays live through the write.
            let count = unsafe {
                syscall(
                    SYS_WRITE,
                    file.0,
                    bytes.as_ptr() as usize,
                    bytes.len(),
                    0,
                    0,
                )
            };
            match count {
                EINTR => continue,
                ..=0 => return Err("could not write native support manifest"),
                count => bytes = &bytes[count as usize..],
            }
        }
        Ok(())
    }

    fn execute_manifest(manifest: Manifest, args: &[&str]) -> WorkerResult<()> {
        let output = manifest.output(args)?;
        let recipe = open_recipe(manifest.recipe_path())?;
        // Reject malformed recipes before creating an output. Rewind this
        // same pinned input instead of resolving its pathname a second time.
        manifest.render(|bytes| read_recipe(&recipe, bytes), |_| Ok(()))?;
        rewind_recipe(&recipe)?;

        let (output_parent, output_name) = open_parent(output)?;
        let mut name = [0; MAX_COMPONENT_BYTES + 1];
        let output_name = component_name(output_name, &mut name)?;
        let output = create_regular_at(&output_parent, output_name)?;
        manifest.render(
            |bytes| read_recipe(&recipe, bytes),
            |bytes| write_manifest(&output, bytes),
        )
    }

    fn create_regular_at(parent: &Fd, name: &CStr) -> WorkerResult<Fd> {
        // SAFETY: the leaf is terminated, the parent is pinned, and O_EXCL
        // prevents replacing any existing file or link.
        let output_fd = unsafe {
            syscall(
                SYS_OPENAT,
                parent.0,
                name.as_ptr() as usize,
                O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC,
                0o444,
                0,
            )
        };
        if output_fd < 0 {
            return Err("could not create the declared native support file");
        }
        Ok(Fd(output_fd as usize))
    }

    fn mkdir_at(parent: &Fd, name: &CStr) -> WorkerResult<()> {
        // SAFETY: the leaf is terminated and mkdirat does not replace entries.
        let result = unsafe { syscall(SYS_MKDIRAT, parent.0, name.as_ptr() as usize, 0o755, 0, 0) };
        if result < 0 {
            return Err("could not create the declared symlink tree directory");
        }
        Ok(())
    }

    fn create_symlink_at(parent: &Fd, name: &CStr, target: &CStr) -> WorkerResult<()> {
        // SAFETY: the names are terminated and symlinkat never replaces entries.
        let result = unsafe {
            syscall(
                SYS_SYMLINKAT,
                target.as_ptr() as usize,
                parent.0,
                name.as_ptr() as usize,
                0,
                0,
            )
        };
        if result < 0 {
            return Err("could not create the declared symlink tree link");
        }
        Ok(())
    }

    fn write_tree_row(root: &Fd, row: symlink_tree::Row<'_>) -> WorkerResult<()> {
        use symlink_tree::Row;
        let path = match row {
            Row::Directory(path) | Row::EmptyFile(path) | Row::Symlink { path, .. } => path,
        };
        let (parent, leaf) = open_parent_from(root.0, path)?;
        let parent = parent.as_ref().unwrap_or(root);
        let mut name = [0; MAX_COMPONENT_BYTES + 1];
        let leaf = component_name(leaf, &mut name)?;
        match row {
            Row::Directory(_) => mkdir_at(parent, leaf),
            Row::EmptyFile(_) => create_regular_at(parent, leaf).map(drop),
            Row::Symlink { target, .. } => {
                let mut bytes = [0; MAX_PATH_BYTES];
                bytes[..target.len()].copy_from_slice(target.as_bytes());
                let target = CStr::from_bytes_with_nul(&bytes[..=target.len()])
                    .map_err(|_| "invalid symlink tree target")?;
                create_symlink_at(parent, leaf, target)
            }
        }
    }

    fn execute_symlink_tree(tree: SymlinkTree<'_>) -> WorkerResult<()> {
        let mut name = [0; MAX_COMPONENT_BYTES + 1];
        let (input_parent, input_name) = open_parent(tree.input_manifest)?;
        let input = open_at(
            input_parent.0,
            component_name(input_name, &mut name)?,
            OPEN_PATH,
        )?;
        if target_mode(&input)? & S_IFMT != S_IFREG {
            return Err("symlink tree input manifest must be a regular file");
        }

        let recipe = open_recipe(symlink_tree::RECIPE_PATH)?;
        tree.visit(|bytes| read_recipe(&recipe, bytes), |_| Ok(()))?;
        rewind_recipe(&recipe)?;
        let (parent, leaf) = open_parent(tree.output)?;
        let leaf = component_name(leaf, &mut name)?;
        mkdir_at(&parent, leaf)?;
        let root = open_at(parent.0, leaf, OPEN_PATH | O_DIRECTORY)?;
        tree.visit(
            |bytes| read_recipe(&recipe, bytes),
            |row| write_tree_row(&root, row),
        )?;

        // The public MANIFEST is added only after every declared layout entry.
        let mut target = [0; MAX_PATH_BYTES];
        let length = tree.manifest_target.write_nul_terminated(&mut target);
        let target = CStr::from_bytes_with_nul(&target[..=length])
            .map_err(|_| "invalid symlink tree MANIFEST target")?;
        create_symlink_at(&root, c"MANIFEST", target)
    }

    fn observe_runfiles_input(
        kind: runfiles_metadata::Kind,
        path: &str,
    ) -> WorkerResult<runfiles_metadata::Metadata> {
        use runfiles_metadata::Kind;
        use runfiles_metadata::Metadata;

        let (parent, leaf) = open_parent(path)?;
        let mut name = [0; MAX_COMPONENT_BYTES + 1];
        let file = open_at(parent.0, component_name(leaf, &mut name)?, OPEN_PATH)?;
        let fields = STATX_TYPE_MODE | if kind == Kind::File { STATX_SIZE } else { 0 };
        let facts = target_stat(&file, fields)?;
        match (kind, facts.mode & S_IFMT) {
            (Kind::File, S_IFREG) => Ok(Metadata::File {
                length: facts.size,
                executable: facts.mode & S_IXUSR != 0,
            }),
            (Kind::Directory, S_IFDIR) => Ok(Metadata::Directory),
            _ => Err("runfiles input has a different kind from its declaration"),
        }
    }

    fn execute_runfiles_metadata(args: &[&str]) -> WorkerResult<()> {
        if args != ["runfiles-metadata"] {
            return Err("expected runfiles-metadata without arguments");
        }
        let recipe = open_recipe(runfiles_metadata::RECIPE_PATH)?;
        runfiles_metadata::validate(|bytes| read_recipe(&recipe, bytes))?;
        rewind_recipe(&recipe)?;

        let (parent, leaf) = open_parent(runfiles_metadata::RESULT_PATH)?;
        let mut name = [0; MAX_COMPONENT_BYTES + 1];
        let output = create_regular_at(&parent, component_name(leaf, &mut name)?)?;
        runfiles_metadata::render(
            |bytes| read_recipe(&recipe, bytes),
            |bytes| write_manifest(&output, bytes),
            observe_runfiles_input,
        )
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
        let count = match unsafe { stack.read() } {
            2 => 1,
            3 => 2,
            4 => 3,
            5 => 4,
            _ => return Err("incorrect native support worker argument count"),
        };
        let mut args = [""; 4];
        for (index, arg) in args[..count].iter_mut().enumerate() {
            let pointer = unsafe { stack.add(index + 2).read() } as *const u8;
            *arg = unsafe { argument(pointer)? };
        }
        match args[0] {
            "repo-mapping-manifest" => execute_manifest(Manifest::RepoMapping, &args[..count]),
            "source-symlink-manifest" => execute_manifest(Manifest::SourceSymlink, &args[..count]),
            "symlink-tree" => execute_symlink_tree(SymlinkTree::parse(&args[..count])?),
            "runfiles-metadata" => execute_runfiles_metadata(&args[..count]),
            _ => execute(ArtifactSymlink::parse(&args[..count])?),
        }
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
    fn repo_mapping_worker_accepts_only_one_nonreserved_output() {
        assert_eq!(
            Manifest::RepoMapping
                .output(&["repo-mapping-manifest", "bazel-out/bin/repo_mapping"])
                .unwrap(),
            "bazel-out/bin/repo_mapping"
        );
        for args in [
            &["repo-mapping-manifest"][..],
            &["repo-mapping-manifest", "__slug_native_support__"],
            &["repo-mapping-manifest", repo_mapping::RECIPE_PATH],
            &["repo-mapping-manifest", "../repo_mapping"],
            &["repo-mapping-manifest", "repo_mapping", "extra"],
        ] {
            assert!(Manifest::RepoMapping.output(args).is_err());
        }
    }

    #[test]
    fn source_manifest_worker_accepts_only_one_nonreserved_output() {
        assert_eq!(
            Manifest::SourceSymlink
                .output(&["source-symlink-manifest", "bazel-out/bin/MANIFEST"])
                .unwrap(),
            "bazel-out/bin/MANIFEST"
        );
        for args in [
            &["source-symlink-manifest"][..],
            &["source-symlink-manifest", source_manifest::RECIPE_PATH],
            &["source-symlink-manifest", "../MANIFEST"],
            &["source-symlink-manifest", "MANIFEST", "extra"],
            &["repo-mapping-manifest", "MANIFEST"],
        ] {
            assert!(Manifest::SourceSymlink.output(args).is_err());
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
