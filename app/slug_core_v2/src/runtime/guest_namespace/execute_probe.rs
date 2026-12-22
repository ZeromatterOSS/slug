use std::io::Write;
use std::process::Command;
use std::sync::Mutex;

use slug_workspace_v2::ImageDescriptorBudgetError;

use super::*;
use crate::runtime::dice::source_service::SourceServiceLimits;
use crate::runtime::dice::source_service::SourceServiceScope;
use crate::runtime::repository_physical_root::PhysicalRootError;
use crate::runtime::repository_physical_root::RepositoryRootResourceLimits;
use crate::runtime::repository_physical_root::RepositoryRootResources;
use crate::runtime::repository_physical_root::RepositoryWorkspaceCommand;

#[path = "execute_probe/ordinary_bazel.rs"]
mod ordinary_bazel;
#[path = "execute_probe/staged_replay.rs"]
mod staged_replay;

// The fixture uses raw syscalls so an independently changing libc startup
// cannot mask which selected entry and descriptor permissions were exercised.
const PROBE: &str = r#"
.text
.global _start
_start:
    mov %rsp, %r14
    mov $3, %edi
check_fds:
    mov $72, %eax
    mov $1, %esi
    xor %edx, %edx
    syscall
    cmp $-9, %eax
    jne failed
    inc %edi
    cmp $64, %edi
    jne check_fds
    mov 24(%rsp), %rax
    cmpb $100, (%rax)
    je denied
    cmpb $97, (%rax)
    je reexec
    cmpb $111, (%rax)
    je overlay
    cmpb $109, (%rax)
    je move_overlay_parent
    cmpb $116, (%rax)
    je replace_overlay_parent
    cmpb $114, (%rax)
    je replay_output
    mov $257, %eax
    mov $-100, %edi
    mov 16(%rsp), %rsi
    xor %edx, %edx
    xor %r10d, %r10d
    syscall
    test %eax, %eax
    js failed
    mov %eax, %edi
    sub $16, %rsp
    mov %rsp, %rsi
    mov $9, %edx
    xor %eax, %eax
    syscall
    cmp $9, %eax
    jne failed
    mov $1, %eax
    mov $1, %edi
    syscall
    mov $1, %eax
    mov $2, %edi
    syscall
    mov $257, %eax
    mov $-100, %edi
    mov 32(%r14), %rsi
    mov $577, %edx
    mov $384, %r10d
    syscall
    test %eax, %eax
    js failed
    mov %eax, %r15d
    mov %r15d, %edi
    mov %rsp, %rsi
    mov $9, %edx
    mov $1, %eax
    syscall
    cmp $9, %eax
    jne failed
    mov $91, %eax
    mov %r15d, %edi
    mov $416, %esi
    syscall
    test %eax, %eax
    jne failed
    mov $3, %eax
    mov %r15d, %edi
    syscall
    mov $257, %eax
    mov $-100, %edi
    mov 32(%r14), %rsi
    mov $193, %edx
    mov $384, %r10d
    syscall
    cmp $-17, %eax
    jne failed
    mov $257, %eax
    mov $-100, %edi
    mov 40(%r14), %rsi
    mov $524481, %edx
    mov $384, %r10d
    syscall
    test %eax, %eax
    js failed
    mov %eax, %edi
    mov %rsp, %rsi
    mov $9, %edx
    mov $1, %eax
    syscall
    cmp $9, %eax
    jne failed
    mov $83, %eax
    lea output_dir(%rip), %rdi
    mov $0750, %esi
    syscall
    test %eax, %eax
    jne failed
    mov $258, %eax
    mov $-100, %edi
    lea output_dir(%rip), %rsi
    mov $0750, %edx
    syscall
    cmp $-17, %eax
    jne failed
    mov $316, %eax
    mov $-100, %edi
    mov 40(%r14), %rsi
    mov $-100, %edx
    lea moved_file(%rip), %r10
    mov $1, %r8d
    syscall
    test %eax, %eax
    jne failed
    mov $316, %eax
    mov $-100, %edi
    mov 32(%r14), %rsi
    mov $-100, %edx
    lea moved_file(%rip), %r10
    mov $1, %r8d
    syscall
    cmp $-17, %eax
    jne failed
    mov $84, %eax
    lea output_dir(%rip), %rdi
    syscall
    cmp $-39, %eax
    jne failed
    mov $263, %eax
    mov $-100, %edi
    lea removed_file(%rip), %rsi
    xor %edx, %edx
    syscall
    test %eax, %eax
    jne failed
    mov $87, %eax
    lea removed_file(%rip), %rdi
    syscall
    cmp $-2, %eax
    jne failed
    mov $83, %eax
    lea removed_dir(%rip), %rdi
    mov $0700, %esi
    syscall
    test %eax, %eax
    jne failed
    mov $84, %eax
    lea removed_dir(%rip), %rdi
    syscall
    test %eax, %eax
    jne failed
    mov $83, %eax
    lea empty_dir(%rip), %rdi
    mov $0700, %esi
    syscall
    test %eax, %eax
    jne failed
    mov $37, %edi
    jmp finish
replay_output:
    mov $257, %eax
    mov $-100, %edi
    mov 32(%r14), %rsi
    xor %edx, %edx
    xor %r10d, %r10d
    syscall
    test %eax, %eax
    js failed
    mov %eax, %edi
    sub $16, %rsp
    mov %rsp, %rsi
    mov $16, %edx
    xor %eax, %eax
    syscall
    cmp $5, %eax
    jne failed
    cmpl $0x746c6564, (%rsp)
    jne failed
    cmpb $0x61, 4(%rsp)
    jne failed
    mov $257, %eax
    mov $-100, %edi
    mov 16(%r14), %rsi
    xor %edx, %edx
    xor %r10d, %r10d
    syscall
    test %eax, %eax
    js failed
    mov %eax, %edi
    sub $16, %rsp
    mov %rsp, %rsi
    mov $16, %edx
    xor %eax, %eax
    syscall
    cmp $11, %eax
    jne failed
    mov %eax, %edx
    mov $1, %eax
    mov $1, %edi
    syscall
    mov $23, %edi
    jmp finish
denied:
    mov $88, %eax
    mov 32(%rsp), %rdi
    lea removed_dir(%rip), %rsi
    syscall
    jmp failed
reexec:
    mov $59, %eax
    mov 8(%rsp), %rdi
    lea 8(%rsp), %rsi
    xor %edx, %edx
    syscall
    jmp failed
overlay:
    mov $257, %eax
    mov $-100, %edi
    mov 8(%rsp), %rsi
    mov $513, %edx
    syscall
    jmp failed
move_overlay_parent:
    mov $82, %eax
    lea overlay_dir(%rip), %rdi
    lea removed_dir(%rip), %rsi
    syscall
    jmp failed
replace_overlay_parent:
    mov $264, %eax
    mov $-100, %edi
    lea removed_dir(%rip), %rsi
    mov $-100, %edx
    lea overlay_dir(%rip), %r10
    syscall
failed:
    mov $99, %edi
finish:
    mov $60, %eax
    syscall
.section .rodata
output_dir: .asciz "/__slug_module/output"
moved_file: .asciz "output/final"
removed_file: .asciz "discard"
removed_dir: .asciz "transient"
empty_dir: .asciz "empty"
overlay_dir: .asciz "bin"
.section .note.GNU-stack,"",@progbits
"#;

#[test]
#[ignore = "requires installed native helper, GNU loader assets, host gcc and MAP_DROPPABLE"]
fn installed_selected_dynamic_startup_certifies_pathname_metadata() {
    let input = tempfile::tempdir().unwrap();
    let source = input.path().join("probe.c");
    let elf = input.path().join("dynamic");
    fs::write(
        &source,
        r#"
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <unistd.h>
static const struct stat readonly;
int main(int argc, char **argv) {
    const char expected[] = "/__slug_module/bin/generator";
    char link[sizeof expected];
    memset(link, '!', sizeof link);
    if (readlinkat(-1, "/proc/self/exe", link, sizeof link) != sizeof expected - 1 ||
        memcmp(link, expected, sizeof expected - 1) || link[sizeof expected - 1] != '!') return 51;
    memset(link, '!', sizeof link);
    if (readlink("/proc/self/exe", link, 4) != 4 || memcmp(link, expected, 4) || link[4] != '!') return 52;
    if (syscall(SYS_readlinkat, -1, "/proc/self/exe", link, 0) != -1 || errno != EINVAL) return 53;
    if (argc != 3) return 48;
    size_t alias_length = strlen(argv[2]);
    memset(link, '!', sizeof link);
    if (alias_length <= 4 || alias_length >= sizeof link ||
        readlink("/lib64", link, sizeof link) != alias_length ||
        memcmp(link, argv[2], alias_length) || link[alias_length] != '!') return 64;
    memset(link, '!', sizeof link);
    if (readlinkat(-1, "/lib64", link, 4) != 4 || memcmp(link, argv[2], 4)
        || link[4] != '!') return 65;
    if (readlink("/etc/ld.so.cache", link, sizeof link) != -1 || errno != EINVAL) return 66;
    if (readlink("/etc/ld.so.cache/child", link, sizeof link) != -1 || errno != ENOTDIR) return 68;
    struct stat named, descriptor;
    if (access("/etc/ld.so.cache", R_OK) || access("/lib64", X_OK)) return 38;
    if (access("/etc/ld.so.preload", R_OK) != -1 || errno != ENOENT) return 39;
    if (readlink("/etc/ld.so.preload", link, sizeof link) != -1 || errno != ENOENT) return 67;
    if (faccessat(AT_FDCWD, ".", R_OK | X_OK, AT_EACCESS)) return 40;
    int cache = open("/etc/ld.so.cache", O_RDONLY | O_CLOEXEC);
    if (cache < 0 || syscall(SYS_newfstatat, cache, "", &descriptor, AT_EMPTY_PATH)) return 41;
    if (syscall(SYS_newfstatat, AT_FDCWD, "/etc/ld.so.cache", &named, 0) ||
        !S_ISREG(named.st_mode) || named.st_size <= 0 ||
        named.st_ino != descriptor.st_ino || named.st_dev != descriptor.st_dev ||
        named.st_size != descriptor.st_size) return 42;
    if (syscall(SYS_stat, "/etc/ld.so.cache", &named) ||
        named.st_ino != descriptor.st_ino || named.st_dev != descriptor.st_dev ||
        named.st_size != descriptor.st_size) return 74;
    struct statx pathx, fdx;
    const unsigned mask = STATX_BASIC_STATS | STATX_BTIME;
    if (syscall(SYS_statx, 0, NULL, 0, mask, NULL) != -1 || errno != EFAULT ||
        syscall(SYS_stat, NULL, &named) != -1 || errno != EFAULT ||
        syscall(SYS_newfstatat, AT_FDCWD, NULL, &named, 0) != -1 ||
        errno != EFAULT) return 76;
    if (statx(AT_FDCWD, "/etc/ld.so.cache", 0, mask, &pathx) ||
        statx(cache, "", AT_EMPTY_PATH, mask, &fdx) ||
        pathx.stx_ino != fdx.stx_ino || pathx.stx_size != fdx.stx_size ||
        pathx.stx_mnt_id != fdx.stx_mnt_id || close(cache)) return 58;
    if (syscall(SYS_newfstatat, AT_FDCWD, "/lib64/../lib64/", &named, 0) ||
        !S_ISDIR(named.st_mode)) return 43;
    if (syscall(SYS_newfstatat, AT_FDCWD, ".", &named, 0) || !S_ISDIR(named.st_mode)) return 44;
    memset(&named, 0xa5, sizeof named);
    if (syscall(SYS_newfstatat, AT_FDCWD, "/etc/ld.so.preload", &named, 0) != -1 ||
        errno != ENOENT || (unsigned char) *(char *)&named != 0xa5) return 45;
    if (syscall(SYS_stat, "/etc/ld.so.preload", &named) != -1 ||
        errno != ENOENT || (unsigned char) *(char *)&named != 0xa5) return 75;
    if (syscall(SYS_newfstatat, AT_FDCWD, "/etc/ld.so.cache/child", &named, 0) != -1 ||
        errno != ENOTDIR) return 46;
    if (syscall(SYS_newfstatat, AT_FDCWD, "/etc/ld.so.cache", &readonly, 0) != -1 ||
        errno != EFAULT) return 47;
    if (argv[1][0] == 'u') {
        syscall(SYS_newfstatat, AT_FDCWD, "/etc/slug-unowned-stat", &named, 0);
        return 49;
    }
    if (argv[1][0] == 'x') {
        syscall(SYS_statx, AT_FDCWD, "/etc/slug-unowned-stat", 0, mask, NULL);
        return 77;
    }
    if (argv[1][0] == 'w') {
        syscall(SYS_set_tid_address, &named);
        syscall(SYS_newfstatat, AT_FDCWD, "/etc/ld.so.cache", &named, 0);
        return 50;
    }
    if (argv[1][0] == 'p') {
        readlinkat(AT_FDCWD, "/proc/self/cwd", link, sizeof link);
        return 54;
    }
    if (argv[1][0] == 'l') {
        readlink("/etc/slug-unowned-link", link, sizeof link);
        return 69;
    }
    if (argv[1][0] == 's') {
        fcntl(0, F_SETFL, O_NONBLOCK);
        return 72;
    }
    if (argv[1][0] == 'f') {
        open("/proc/self/exe", O_RDONLY | O_CLOEXEC);
        return 55;
    }
    if (strchr("zrd", argv[1][0])) {
        /* MAP_DROPPABLE can be zeroed independently of the trace stop. */
        const int droppable = 0x08;
        char *mapped = mmap(NULL, 4096, PROT_READ | PROT_WRITE, droppable | MAP_ANONYMOUS, -1, 0);
        if (mapped == MAP_FAILED) return 56;
        if (argv[1][0] == 'r') {
            mremap(mapped, 4096, 8192, MREMAP_MAYMOVE);
            return 59;
        }
        if (argv[1][0] == 'd') {
            madvise(mapped, 4096, MADV_DONTNEED);
            return 70;
        }
        strcpy(mapped, "/etc/ld.so.cache");
        open(mapped, O_RDONLY | O_CLOEXEC);
        return 57;
    }
    char random_seed[16];
    if (syscall(SYS_getrandom, random_seed, sizeof random_seed, 4 /* GRND_INSECURE */)
        != sizeof random_seed) return 60;
    char *memory = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    if (memory == MAP_FAILED) return 61;
    memory[4095] = 's';
    char *grown = mremap(memory, 4096, 8192, MREMAP_MAYMOVE);
    if (grown == MAP_FAILED || grown[4095] != 's' || grown[8191] != 0) return 62;
    if (madvise(grown, 4096, MADV_DONTNEED) || grown[4095] != 0 ||
        madvise(grown, 4096, MADV_FREE) ||
        madvise(grown + 4096, 4096, 102 /* MADV_GUARD_INSTALL */)) return 71;
    if (munmap(grown, 8192)) return 63;
    int ends[2];
    if (pipe2(ends, O_CLOEXEC) || fcntl(ends[1], F_SETFL, O_NONBLOCK) ||
        (fcntl(ends[1], F_GETFL, 0) & O_NONBLOCK) != O_NONBLOCK ||
        fcntl(ends[1], F_SETFL, 0) ||
        (fcntl(ends[1], F_GETFL, 0) & O_NONBLOCK) != 0 ||
        close(ends[0]) || close(ends[1])) return 73;
    puts("GNU dynamic output");
    return 37;
}
"#,
    )
    .unwrap();
    assert!(
        Command::new("/usr/bin/gcc")
            .args(["-O3", "-o"])
            .arg(&elf)
            .arg(&source)
            .status()
            .unwrap()
            .success()
    );
    let sha = hex::encode(sha2::Sha256::digest(fs::read(&elf).unwrap()));
    let loader = std::path::PathBuf::from(std::env::var_os("SLUG_RUNTIME_LOADER_SOURCE").unwrap());
    let alias = std::path::PathBuf::from(std::env::var_os("SLUG_RUNTIME_LOADER_ALIAS").unwrap());
    let alias_literal = fs::read_link(&alias).unwrap();
    let alias_target = literal(alias_literal.as_os_str().as_encoded_bytes());
    let libc = loader.with_file_name("libc.so.6");
    let cache = Path::new("/etc/ld.so.cache");
    let preload = Path::new("/etc/ld.so.preload");
    assert_eq!(
        fs::symlink_metadata(preload).unwrap_err().raw_os_error(),
        Some(libc::ENOENT)
    );
    for (missing, case) in [
        (true, "good"),
        (false, "good"),
        (true, "unowned"),
        (true, "x-unowned"),
        (true, "writer"),
        (true, "proc"),
        (true, "follow"),
        (true, "zero"),
        (true, "remap"),
        (true, "discard"),
        (true, "link"),
        (true, "setfl"),
    ] {
        let fixture = Fixture::new(&format!(
            r#"
def impl(ctx):
    tool=ctx.path('bin/generator')
    ctx.download(url='file://{}',output=tool,sha256='{sha}',executable=True)
    ctx.execute([tool, '{case}', {alias_target}])
ext=module_extension(implementation=impl)
"#,
            elf.display()
        ));
        let absence = if missing { &[preload][..] } else { &[] };
        let policy = host_leaf_policy(
            &fixture.runtime,
            &[&loader, &libc, cache],
            &[&alias],
            absence,
        );
        run_selected(&fixture, &policy, |result| match (missing, case, result) {
            (true, "good", Ok(workspace)) => assert_eq!(
                process_output(workspace.result()),
                (37, b"GNU dynamic output\n".as_slice(), b"".as_slice())
            ),
            (false, _, Err(PhysicalRootError::Io(error)))
            | (true, "unowned" | "x-unowned", Err(PhysicalRootError::Io(error))) => {
                assert_eq!(
                    error.to_string(),
                    "selected runtime path lacks certified metadata"
                )
            }
            (true, "writer" | "zero" | "remap" | "discard", Err(PhysicalRootError::Io(error))) => {
                assert_eq!(error.to_string(), "repository helper stage 21 errno 22")
            }
            (true, "proc" | "setfl", Err(PhysicalRootError::Io(error))) => {
                assert_eq!(error.to_string(), "repository helper stage 21 errno 1")
            }
            (true, "follow", Err(PhysicalRootError::Io(error))) => {
                assert_eq!(
                    error.to_string(),
                    "selected runtime path lacks a certified read"
                )
            }
            (true, "link", Err(PhysicalRootError::Io(error))) => {
                assert_eq!(
                    error.to_string(),
                    "selected runtime path lacks a certified link lookup"
                )
            }
            (_, _, Err(error)) => panic!("selected dynamic startup {case}: {error:?}"),
            _ => panic!("unexpected successful selected dynamic startup {case}"),
        });
    }
}

#[test]
#[ignore = "requires installed native helper, GNU loader assets and pinned host rustc"]
fn installed_selected_rust_startup_uses_only_its_process_maps() {
    let input = tempfile::tempdir().unwrap();
    let source = input.path().join("probe.rs");
    let elf = input.path().join("rust-startup");
    fs::write(
        &source,
        r#"
const OVERCOMMIT: &str = "/proc/sys/vm/overcommit_memory";
const THP: &str = "/sys/kernel/mm/transparent_hugepage/enabled";

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("foreign") => { let _ = std::fs::File::open("/proc/1/maps"); }
        Some("foreign-statm") => { let _ = std::fs::File::open("/proc/1/statm"); }
        Some("sibling-sysctl") => { let _ = std::fs::File::open("/proc/sys/vm/overcommit_ratio"); }
        Some("sibling-sysfs") => {
            let _ = std::fs::File::open("/sys/kernel/mm/transparent_hugepage/defrag");
        }
        Some("write") => { let _ = std::fs::OpenOptions::new().write(true).open("/proc/self/maps"); }
        Some("write-kernel") => { let _ = std::fs::OpenOptions::new().write(true).open(THP); }
        Some("good") => {
            let statm = std::fs::read_to_string("/proc/self/statm").unwrap();
            let mut words = statm.split_ascii_whitespace();
            assert!(words.next().unwrap().parse::<u64>().unwrap() > 0);
            assert_eq!(words.count(), 6);
            print!("{}{}", std::fs::read_to_string(OVERCOMMIT).unwrap(),
                std::fs::read_to_string(THP).unwrap());
        }
        _ => std::process::exit(48),
    }
    std::process::exit(37);
}
"#,
    )
    .unwrap();
    let rustc = std::env::var_os("SLUG_RUNTIME_RUSTC").expect("select the pinned host rustc");
    assert!(
        Command::new(rustc)
            .args(["-C", "opt-level=3", "-o"])
            .arg(&elf)
            .arg(&source)
            .status()
            .unwrap()
            .success()
    );
    let sha = hex::encode(sha2::Sha256::digest(fs::read(&elf).unwrap()));
    let loader = std::path::PathBuf::from(std::env::var_os("SLUG_RUNTIME_LOADER_SOURCE").unwrap());
    let alias = std::path::PathBuf::from(std::env::var_os("SLUG_RUNTIME_LOADER_ALIAS").unwrap());
    let mut files = vec![loader.clone(), Path::new("/etc/ld.so.cache").to_owned()];
    let mut aliases = vec![alias];
    for name in ["libc.so.6", "libgcc_s.so.1"] {
        add_host_library(&loader.with_file_name(name), &mut files, &mut aliases);
    }
    let files: Vec<_> = files.iter().map(|path| path.as_path()).collect();
    let aliases: Vec<_> = aliases.iter().map(|path| path.as_path()).collect();
    let mut expected = fs::read("/proc/sys/vm/overcommit_memory").unwrap();
    expected.extend(fs::read("/sys/kernel/mm/transparent_hugepage/enabled").unwrap());
    for case in [
        "good",
        "foreign",
        "foreign-statm",
        "sibling-sysctl",
        "sibling-sysfs",
        "write",
        "write-kernel",
    ] {
        let fixture = Fixture::new(&format!(
            r#"
def impl(ctx):
    tool=ctx.path('bin/generator')
    ctx.download(url='file://{}',output=tool,sha256='{sha}',executable=True)
    ctx.execute([tool, '{case}'])
ext=module_extension(implementation=impl)
"#,
            elf.display()
        ));
        let policy = host_leaf_policy(
            &fixture.runtime,
            &files,
            &aliases,
            &[Path::new("/etc/ld.so.preload")],
        );
        run_selected(&fixture, &policy, |result| match (case, result) {
            ("good", Ok(workspace)) => assert_eq!(
                process_output(workspace.result()),
                (37, expected.as_slice(), b"".as_slice())
            ),
            (
                "foreign" | "foreign-statm" | "sibling-sysctl" | "sibling-sysfs",
                Err(PhysicalRootError::Io(error)),
            ) => assert_eq!(
                error.to_string(),
                "selected runtime path lacks a certified read"
            ),
            ("write" | "write-kernel", Err(PhysicalRootError::Io(error))) => {
                assert_eq!(error.to_string(), "repository helper stage 21 errno 1")
            }
            (_, Err(error)) => panic!("selected Rust startup {case}: {error:?}"),
            _ => panic!("unexpected successful selected Rust startup {case}"),
        });
    }
}

fn assemble_selected_probe(directory: &Path) -> PathBuf {
    assemble_probe_source(directory, PROBE)
}

fn assemble_probe_source(directory: &Path, probe: &str) -> PathBuf {
    let source = directory.join("probe.S");
    let object = directory.join("probe.o");
    let elf = directory.join("generator");
    fs::write(&source, probe).unwrap();
    for (program, args) in [
        (
            "/usr/bin/as",
            [
                std::ffi::OsStr::new("-o"),
                object.as_os_str(),
                source.as_os_str(),
            ],
        ),
        (
            "/usr/bin/ld",
            [
                std::ffi::OsStr::new("-o"),
                elf.as_os_str(),
                object.as_os_str(),
            ],
        ),
    ] {
        assert!(Command::new(program).args(args).status().unwrap().success());
    }
    elf
}

#[test]
#[ignore = "requires the installed native helper, host GNU as/ld and a finite supervisor"]
fn installed_selected_payload_executes_the_sealed_generator_and_denies_unknown_operations() {
    let input = tempfile::tempdir().unwrap();
    let elf = assemble_selected_probe(input.path());
    let asset = input.path().join("owned");
    let unowned = input.path().join("unowned");
    let contents = b"certified";
    fs::write(&asset, contents).unwrap();
    fs::write(&unowned, contents).unwrap();
    let sha = hex::encode(sha2::Sha256::digest(fs::read(&elf).unwrap()));
    let run = |path: &Path, kind: &str| {
        let url = if kind == "good" {
            "https://selected-generator.invalid/generator".to_owned()
        } else {
            format!("file://{}", elf.display())
        };
        let source = format!(
            r#"
def write_proof(ctx):
    ctx.file('BUILD.bazel', "exports_files(['value'])\n")
    ctx.file('value', ctx.attr.value, executable=False)
proof = repository_rule(implementation=write_proof, attrs={{'value':attr.string()}})
def impl(ctx):
    ctx.watch(Label('//:marker'))
    marker = ctx.path(Label('//:marker'))
    marker_path = str(marker)
    tool=ctx.path('bin/generator')
    ctx.download(url='{url}',output=tool,sha256='{sha}',executable=True)
    result = ctx.path('result')
    ctx.file(result,ctx.getenv('SLUG_SELECTED_SEED', 'default-seed'))
    ctx.file('discard','removed-before-capture')
    execution = ctx.execute([tool,'{}','{kind}', 'result', '/__slug_module/fresh'])
    if execution.return_code != 37 or execution.stdout != 'certified' or execution.stderr != 'certified':
        fail('incorrect prior process result')
    if ctx.read(result) != 'certified' or ctx.read('output/final', watch='no') != 'certified':
        fail('incorrect prior scratch tree')
    ctx.file(result, 'replacement', executable=True)
    next_marker = ctx.path(Label('//:next_marker'))
    second = ctx.execute([tool, result, 'replay', next_marker])
    if second.return_code != 23 or second.stdout != 'replacement' or second.stderr:
        fail('incorrect second process result')
    ctx.watch(marker_path)
    proof(name='proof', value=second.stdout + ':' + ctx.read('output/final') + ':' + ctx.read(marker))
    print('selected-replay-completed')
ext=module_extension(implementation=impl)
"#,
            path.display()
        );
        let fixture = Fixture::new(&source);
        fs::write(
            fixture.workspace.path().join("BUILD.bazel"),
            "exports_files(['marker', 'next_marker'])\n",
        )
        .unwrap();
        fs::write(fixture.workspace.path().join("next_marker"), b"delta").unwrap();
        let policy = host_leaf_policy(&fixture.runtime, &[&asset], &[], &[]);
        let mut request = NativeDemandRequestInputBundle::normalized_initial();
        request.runtime_sources = Some(policy.dupe());
        request.guest_namespace = Some(
            guest(11)
                .with_label_data(slug_bzlmod_v2::GuestLabelDataPolicy::IssuedFileLeaves {
                    max_witnesses: 8,
                })
                .unwrap(),
        );
        request.lockfile_mode = LockfileMode::Off;
        request.archive_distdirs = crate::runtime::ArchiveDistdirPolicy::from_request(
            fixture.workspace.path(),
            &[input.path().to_str().unwrap().to_owned()],
        )
        .unwrap();
        request.repository_environment =
            slug_bzlmod_v2::RepositoryEnvironmentSnapshot::from_canonical(Arc::from([
                slug_bzlmod_v2::RepositoryEnvironmentEntry::new(
                    "SLUG_SELECTED_SEED",
                    Arc::<str>::from("command-seed"),
                ),
            ]))
            .unwrap();
        let view = |scope: &Arc<SourceServiceScope>| {
            if kind == "good" {
                let active = prepare_first_from_query(&fixture, &request, scope);
                (active.view().dupe(), Some(active))
            } else {
                (prepare(&fixture, &policy, guest(11)), None)
            }
        };
        run_selected_command(
            &fixture,
            kind == "good",
            view,
            |command, result, active| match (kind, result) {
                ("good", Ok(mut workspace)) => {
                    assert_eq!(
                        process_output(workspace.result()),
                        (37, contents.as_slice(), contents.as_slice())
                    );
                    let result = workspace.result();
                    assert_eq!(
                        result.prefix(),
                        workspace.facts().profile().tool_sources().prefix().prefix()
                    );
                    let entry = |name| {
                        result
                            .entry(name)
                            .map(|entry| (entry.mode(), entry.blob().map(|blob| blob.bytes())))
                    };
                    assert_eq!(entry("result"), Some((0o640, Some(contents.as_slice()))));
                    assert_eq!(
                        entry("output/final"),
                        Some((0o600, Some(contents.as_slice())))
                    );
                    assert_eq!(
                        entry("bin/generator"),
                        Some((0o755, Some(fs::read(&elf).unwrap().as_slice()))),
                    );
                    assert!(
                        result
                            .entry("bin/generator")
                            .unwrap()
                            .blob()
                            .unwrap()
                            .download()
                            .is_some()
                    );
                    assert_eq!(entry("empty"), Some((0o700, None)));
                    for removed in ["fresh", "discard", "transient"] {
                        assert_eq!(entry(removed), None);
                    }
                    let mut replay = command
                        .authorize_selected_process_replay(
                            &mut workspace,
                            None,
                            &fixture.runtime.scratch_resources,
                            &|| true,
                        )
                        .unwrap();
                    let first_tools = workspace.facts().profile().tool_sources();
                    let first_proof = first_tools
                        .sources()
                        .next()
                        .unwrap()
                        .scratch_result()
                        .unwrap();
                    let first_cell = slug_bzlmod_v2::SelectedScratchElfMetadataEpochKey::new(
                        first_proof.request(),
                    );
                    let tool_policy = selected_tool_source::tests::key(&fixture).policy();
                    let elf = tool_policy.elf_policy();
                    let mut limits = *elf.limits();
                    limits.max_program_headers -= 1;
                    let next_policy = SelectedToolSourcesPolicy::new(
                        tool_policy.operands(),
                        ElfMetadataPolicy::new(elf.profile(), limits).unwrap(),
                    )
                    .unwrap();
                    let tools = SelectedExtensionToolSourceRequestsKey::new(
                        fixture.key.after_process().unwrap(),
                        next_policy,
                    );
                    let next_key =
                        SelectedGuestNamespaceFactsKey::new(RuntimeSourceProfileKey::new(tools));
                    assert!(matches!(
                        fixture.runtime.begin_native_demand_command(),
                        Err(NativeDemandSessionError::Busy),
                    ));
                    let active = active
                        .unwrap()
                        .prepare_next(next_key.clone(), &replay)
                        .unwrap();
                    fixture.runtime.runtime.block_on(async {
                        let mut tx = fixture.runtime.dice.updater().commit().await;
                        assert!(matches!(
                            tx.compute(&first_cell).await.unwrap(),
                            slug_bzlmod_v2::SelectedScratchElfMetadataEpoch::Unauthorized,
                        ));
                    });
                    let next_view = active.view().dupe();
                    let next = next_view.facts().profile().tool_sources().prefix();
                    assert_eq!(next.prefix().predecessor(), Some(workspace.result()));
                    let scratch_bytes = next
                        .prefix()
                        .seed_files()
                        .map(|(_, blob, _)| blob.bytes().len() as u64)
                        .sum::<u64>();
                    let before = replay.command_scope().snapshot().written_bytes;
                    assert!(matches!(
                        fixture
                            .runtime
                            .runtime
                            .block_on(command.initialize_selected_scratch(next.dupe(), &|| true)),
                        Err(PhysicalRootError::Reservation)
                    ));
                    let mut second = execute_selected_view(
                        &fixture.runtime,
                        command,
                        next_view,
                        Some(&mut replay),
                    )
                    .unwrap();
                    assert_eq!(
                        replay.command_scope().snapshot().written_bytes - before,
                        scratch_bytes + 5
                    );
                    let output = second.result();
                    assert_eq!(
                        process_output(output),
                        (23, b"replacement".as_slice(), b"".as_slice())
                    );
                    let entry = |name| {
                        output
                            .entry(name)
                            .map(|entry| (entry.mode(), entry.blob().map(|blob| blob.bytes())))
                    };
                    assert_eq!(
                        entry("result"),
                        Some((0o755, Some(b"replacement".as_slice())))
                    );
                    assert_eq!(
                        entry("output/final"),
                        Some((0o600, Some(contents.as_slice())))
                    );
                    assert_eq!(entry("empty"), Some((0o700, None)));
                    assert_eq!(entry("discard"), None);
                    let completed = command
                        .authorize_selected_process_replay(
                            &mut second,
                            Some(&replay),
                            &fixture.runtime.scratch_resources,
                            &|| true,
                        )
                        .unwrap();
                    assert_eq!(completed.records().unwrap().completed(), 2);
                    assert!(
                        command
                            .authorize_selected_process_replay(
                                &mut second,
                                None,
                                &fixture.runtime.scratch_resources,
                                &|| true,
                            )
                            .is_err()
                    );
                    let same_command = active.finish(proof_query(&fixture), &completed).unwrap();
                    assert_eq!(
                        same_command
                            .accepted
                            .terminal_for_test()
                            .result()
                            .as_ref()
                            .as_ref()
                            .unwrap()
                            .stdout(),
                        "@proof//:value\n"
                    );
                    assert_selected_process_input_revoked(&fixture);
                    verify_selected_publication(&fixture, &request, &replay, &completed);
                    fixture.replace(&source.replace("replacement", "changed-next-bytes"));
                    assert!(
                        fixture
                            .runtime
                            .prepare_selected_guest_namespace_replay(
                                next_key.clone(),
                                request.clone(),
                                &replay,
                            )
                            .is_err()
                    );
                    fixture.replace(&source);
                    completed.command_scope().cancel();
                    assert!(completed.records().is_err());
                    assert!(
                        fixture
                            .runtime
                            .prepare_selected_guest_namespace_view(
                                next_key,
                                Some(policy.dupe()),
                                Some(guest(11)),
                            )
                            .is_err()
                    );
                }
                ("deny" | "again" | "move" | "target", Err(PhysicalRootError::Io(error))) => {
                    assert_eq!(error.to_string(), "repository helper stage 21 errno 1")
                }
                ("overlay", Err(PhysicalRootError::Io(error))) => {
                    assert_eq!(error.to_string(), "repository helper stage 21 errno 18")
                }
                ("unowned", Err(PhysicalRootError::Io(error))) => assert_eq!(
                    error.to_string(),
                    "selected runtime path lacks a certified read"
                ),
                (_, Err(error)) => panic!("selected execute {kind}: {error:?}"),
                _ => panic!("unexpected successful selected execute {kind}"),
            },
        );
        if kind != "good" {
            fixture.restored();
        }
    };
    run(&asset, "good");
    run(&asset, "deny");
    run(&asset, "again");
    run(&asset, "overlay");
    run(&asset, "move");
    run(&asset, "target");
    run(&unowned, "unowned");
}

fn install_pinned_cargo(fixture: &Fixture) {
    const CARGO_SHA: &str = "6d3e324c36d9e908a21584f2bbf76a560fa87778fa7bbabc8042b8fa16da031c";
    let cargo = std::env::var_os("SLUG_RUNTIME_CARGO").expect("select pinned Cargo");
    let root = fixture.workspace.path();
    fs::create_dir(root.join("bin")).unwrap();
    fs::create_dir(root.join("lib")).unwrap();
    fs::write(
        root.join("BUILD.bazel"),
        "exports_files(['marker', 'bin/cargo'])\n",
    )
    .unwrap();
    copy_pinned(Path::new(&cargo), &root.join("bin/cargo"), CARGO_SHA);
}

fn copy_pinned(source: &Path, destination: &Path, expected: &str) {
    fs::copy(source, destination).unwrap();
    let mut digest = sha2::Sha256::new();
    std::io::copy(&mut fs::File::open(destination).unwrap(), &mut digest).unwrap();
    assert_eq!(hex::encode(digest.finalize()), expected);
}

pub(in crate::runtime::dice) fn cargo_policy(
    runtime: &WorkspaceRuntime,
    certify_root: bool,
    extra_libraries: &[&str],
    extra_missing: &[&Path],
) -> RuntimeSourceDeclarationPolicy {
    let loader = std::path::PathBuf::from(std::env::var_os("SLUG_RUNTIME_LOADER_SOURCE").unwrap());
    let alias = std::path::PathBuf::from(std::env::var_os("SLUG_RUNTIME_LOADER_ALIAS").unwrap());
    let mut files = vec![loader.clone(), Path::new("/etc/ld.so.cache").to_owned()];
    let mut aliases = vec![alias];
    let local = Path::new("/usr/local");
    if fs::symlink_metadata(local).unwrap().is_symlink() {
        aliases.push(local.to_owned());
    }
    let openssl_absence = fs::canonicalize(local).unwrap().join("ssl");
    for name in [
        "libc.so.6",
        "libgcc_s.so.1",
        "libdl.so.2",
        "libm.so.6",
        "libpthread.so.0",
        "librt.so.1",
    ]
    .into_iter()
    .chain(extra_libraries.iter().copied())
    {
        add_host_library(&loader.with_file_name(name), &mut files, &mut aliases);
    }
    let files: Vec<_> = files.iter().map(|path| path.as_path()).collect();
    let aliases: Vec<_> = aliases.iter().map(|path| path.as_path()).collect();
    let mut missing = vec![Path::new("/etc/ld.so.preload"), openssl_absence.as_path()];
    if certify_root {
        missing.push(Path::new("/.cargo"));
    }
    missing.extend_from_slice(extra_missing);
    host_leaf_policy(runtime, &files, &aliases, &missing)
}

#[test]
#[ignore = "requires installed native helper, GNU loader assets and pinned host Cargo"]
fn installed_selected_label_cargo_uses_certified_search_and_config() {
    for (certify_tree, certify_root) in [(true, true), (true, false), (false, true)] {
        let program = if certify_tree {
            "ctx.path(Label('//:marker')).dirname.get_child('bin/cargo')"
        } else {
            "ctx.path(Label('//:bin/cargo'))"
        };
        let fixture = Fixture::new(&format!(
            r#"
def impl(ctx):
    ctx.file('.cargo/config.toml', '[net]\noffline = true\n', executable=False)
    ctx.file('cargo-home/config.toml', '[term]\ncolor = "never"\n', executable=False)
    ctx.file('home/.keep', '', executable=False)
    ctx.execute([{program}, '--version'], environment={{
        'CARGO_HOME':str(ctx.path('cargo-home')),
        'HOME':str(ctx.path('home')),
        'LC_ALL':'C',
    }})
ext=module_extension(implementation=impl)
"#,
        ));
        install_pinned_cargo(&fixture);
        let policy = cargo_policy(&fixture.runtime, certify_root, &[], &[]);
        run_selected(&fixture, &policy, |result| {
            match (certify_tree && certify_root, result) {
                (true, Ok(workspace)) => assert_eq!(
                    process_output(workspace.result()),
                    (
                        0,
                        b"cargo 1.91.0-nightly (24bb93c38 2025-09-10)\n".as_slice(),
                        b"".as_slice(),
                    )
                ),
                (false, Err(PhysicalRootError::Io(error))) => {
                    assert_eq!(
                        error.to_string(),
                        "selected runtime path lacks a certified read"
                    );
                }
                (_, Err(error)) => panic!("selected Cargo startup: {error:?}"),
                _ => panic!("selected Cargo accepted an uncertified lookup"),
            }
        });
    }
}

#[test]
#[ignore = "requires installed native helper, host GNU as/ld, loader assets and pinned Cargo"]
fn installed_selected_vfork_drains_owned_pipes_and_reaps() {
    let input = tempfile::tempdir().unwrap();
    let source = input.path().join("launcher.S");
    let object = input.path().join("launcher.o");
    let launcher = input.path().join("launcher");
    fs::write(
        &source,
        r#"
.text
.global _start
_start:
    cmpq $2, (%rsp)
    je burst
    mov 24(%rsp), %rax
    cmpb $102, 2(%rax) # --foreign-ioctl
    je foreign_ioctl
    mov %rsp, %r12
    mov $2, %ebp
spawn:
    mov $2, %eax # legacy open, O_CLOEXEC | O_LARGEFILE
    lea null_path(%rip), %rdi
    mov $557056, %esi
    xor %edx, %edx
    syscall
    test %eax, %eax
    js failure
    mov %eax, null_fd(%rip)
    mov %eax, %edi
    mov $72, %eax # F_GETFD
    mov $1, %esi
    syscall
    cmp $1, %eax
    jne failure
    mov $293, %eax # pipe2(O_CLOEXEC)
    lea out_pipe(%rip), %rdi
    mov $524288, %esi
    syscall
    test %eax, %eax
    jne failure
    mov $293, %eax
    lea err_pipe(%rip), %rdi
    mov $524288, %esi
    syscall
    test %eax, %eax
    jne failure
    mov $56, %eax
    mov $16657, %edi # CLONE_VM | CLONE_VFORK | SIGCHLD
    lea child_stack_end(%rip), %rsi
    xor %edx, %edx
    xor %r10d, %r10d
    xor %r8d, %r8d
    syscall
    test %rax, %rax
    js failure
    jz child
    mov %rax, %r15
    mov null_fd(%rip), %edi
    mov $3, %eax
    syscall
    mov out_pipe+4(%rip), %edi
    mov $3, %eax
    syscall
    mov err_pipe+4(%rip), %edi
    mov $3, %eax
    syscall
    mov out_pipe(%rip), %edi
    call nonblocking
    mov err_pipe(%rip), %edi
    call nonblocking
    mov out_pipe(%rip), %eax
    mov %eax, pollfds(%rip)
    movl $1, pollfds+4(%rip)
    mov err_pipe(%rip), %eax
    mov %eax, pollfds+8(%rip)
    movl $1, pollfds+12(%rip)
poll_again:
    cmpl $-1, pollfds(%rip)
    jne poll_active
    cmpl $-1, pollfds+8(%rip)
    je drained
poll_active:
    mov $7, %eax
    lea pollfds(%rip), %rdi
    mov $2, %esi
    mov $-1, %edx
    syscall
    test %eax, %eax
    jle failure
    lea pollfds(%rip), %r13
    mov $1, %r14d
check_pipe:
    cmpl $-1, (%r13)
    je next_pipe
    cmpw $0, 6(%r13)
    je next_pipe
    mov (%r13), %edi
    lea buffer(%rip), %rsi
    mov $4096, %edx
    xor %eax, %eax
    syscall
    test %rax, %rax
    js failure
    jz eof
    mov %rax, %rdx
    mov %r14d, %edi
    mov $1, %eax
    syscall
    cmp %rdx, %rax
    jne failure
    jmp next_pipe
eof:
    mov (%r13), %edi
    mov $3, %eax
    syscall
    movl $-1, (%r13)
next_pipe:
    add $8, %r13
    inc %r14d
    cmp $2, %r14d
    jle check_pipe
    jmp poll_again
drained:
    mov %r15, %rdi
    lea status(%rip), %rsi
    xor %edx, %edx
    xor %r10d, %r10d
    mov $61, %eax
    syscall
    cmp %r15, %rax
    jne failure
    cmpl $0, status(%rip)
    jne failure
    dec %ebp
    jnz spawn
    mov $37, %edi
    jmp finish
child:
    mov $33, %eax # dup2 before exec retires the original CLOEXEC ends
    mov null_fd(%rip), %edi
    xor %esi, %esi
    syscall
    test %eax, %eax
    jne failure
    mov $33, %eax
    mov out_pipe+4(%rip), %edi
    mov $1, %esi
    syscall
    cmp $1, %eax
    jne failure
    mov $33, %eax
    mov err_pipe+4(%rip), %edi
    mov $2, %esi
    syscall
    cmp $2, %eax
    jne failure
    mov 32(%r12), %rdi
    lea child_argv(%rip), %rsi
    mov %rdi, 0(%rsi)
    mov 24(%r12), %rax
    mov %rax, 8(%rsi)
    mov 0(%r12), %rax
    lea 16(%r12,%rax,8), %rdx
    mov $59, %eax
    syscall
    jmp failure
foreign_ioctl:
    xor %edi, %edi
    call nonblocking
    jmp failure
nonblocking:
    mov $16, %eax # FIONBIO
    mov $0x5421, %esi
    lea enabled(%rip), %rdx
    syscall
    test %eax, %eax
    jne failure
    ret
burst:
    xor %edi, %edi
    lea buffer(%rip), %rsi
    mov $1, %edx
    xor %eax, %eax
    syscall
    test %eax, %eax
    jne failure
    mov $1, %edi
    call write_burst
    mov $2, %edi
    call write_burst
    xor %edi, %edi
    jmp finish
write_burst:
    lea payload(%rip), %rsi
    mov $131072, %edx
    mov $1, %eax
    syscall
    cmp %rdx, %rax
    jne failure
    ret
failure:
    mov $99, %edi
finish:
    mov $231, %eax
    syscall
.section .rodata
.balign 4
enabled: .long 1
null_path: .asciz "/dev/null"
.bss
.balign 16
child_stack: .skip 16384
child_stack_end:
child_argv: .skip 24
status: .skip 4
null_fd: .skip 4
out_pipe: .skip 8
err_pipe: .skip 8
pollfds: .skip 16
buffer: .skip 4096
payload: .skip 131072
.section .note.GNU-stack,"",@progbits
"#,
    )
    .unwrap();
    assert!(
        Command::new("/usr/bin/as")
            .arg("-o")
            .arg(&object)
            .arg(&source)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("/usr/bin/ld")
            .arg("-o")
            .arg(&launcher)
            .arg(&object)
            .status()
            .unwrap()
            .success()
    );
    let sha = hex::encode(sha2::Sha256::digest(fs::read(&launcher).unwrap()));
    for case in ["cargo", "burst", "unselected", "foreign-ioctl"] {
        let next = match case {
            "unselected" => "marker.get_child('bin/unselected')",
            _ => "cargo",
        };
        let tool = if matches!(case, "burst" | "foreign-ioctl") {
            "bin/burst"
        } else {
            "bin/cargo"
        };
        let argument = if case == "foreign-ioctl" {
            "--foreign-ioctl"
        } else {
            "--version"
        };
        let fixture = Fixture::new(&format!(
            r#"
def impl(ctx):
    generator=ctx.path('bin/launcher')
    ctx.download(url='file://{}',output=generator,sha256='{sha}',executable=True)
    ctx.file('.cargo/config.toml', '[net]\noffline = true\n', executable=False)
    ctx.file('cargo-home/config.toml', '[term]\ncolor = "never"\n', executable=False)
    ctx.file('home/.keep', '', executable=False)
    marker=ctx.path(Label('//:marker')).dirname
    cargo=marker.get_child('{tool}')
    ctx.execute([generator, cargo, '{argument}', {next}], environment={{
        'CARGO_HOME':str(ctx.path('cargo-home')),
        'HOME':str(ctx.path('home')),
        'LC_ALL':'C',
    }})
ext=module_extension(implementation=impl)
"#,
            launcher.display()
        ));
        if tool == "bin/burst" {
            fs::create_dir(fixture.workspace.path().join("bin")).unwrap();
            fs::copy(&launcher, fixture.workspace.path().join(tool)).unwrap();
        } else {
            install_pinned_cargo(&fixture);
        }
        if case == "unselected" {
            fs::copy(&launcher, fixture.workspace.path().join("bin/unselected")).unwrap();
        }
        let policy = cargo_policy(&fixture.runtime, true, &[], &[]);
        let tools = slug_loading_v2::SelectedExtensionToolSourcesKey::new(
            fixture.key.clone(),
            SelectedToolSourcesPolicy::new(
                &[
                    SelectedToolOperand {
                        role: SelectedToolRole::Generator,
                        argument_index: 0,
                    },
                    SelectedToolOperand {
                        role: SelectedToolRole::Cargo,
                        argument_index: 1,
                    },
                ],
                ElfMetadataPolicy::default(),
            )
            .unwrap(),
        );
        let key = SelectedGuestNamespaceFactsKey::new(RuntimeSourceProfileKey::new(
            tools.requests_key().clone(),
        ));
        let view = fixture
            .runtime
            .prepare_selected_guest_namespace_view(key, Some(policy), Some(guest(11)))
            .unwrap();
        run_selected_view(&fixture, view, |result| {
            match (case, result) {
            ("cargo", Ok(workspace)) => assert_eq!(process_output(workspace.result()), (
                37,
                b"cargo 1.91.0-nightly (24bb93c38 2025-09-10)\ncargo 1.91.0-nightly (24bb93c38 2025-09-10)\n".as_slice(),
                b"".as_slice(),
            )),
            ("burst", Ok(workspace)) => {
                let (status, stdout, stderr) = process_output(workspace.result());
                assert_eq!(status, 37);
                for stream in [stdout, stderr] {
                    assert_eq!(stream.len(), 2 * 131072);
                    assert!(stream.iter().all(|byte| *byte == 0));
                }
            }
            ("unselected", Err(PhysicalRootError::Io(error))) => assert_eq!(error.to_string(), "selected descendant lacks a certified executable"),
            ("foreign-ioctl", Err(PhysicalRootError::Io(error))) => assert_eq!(error.to_string(), "repository helper stage 21 errno 1"),
            (_, Err(error)) => panic!("selected Cargo descendant: {error:?}"),
            _ => panic!("selected runner accepted {case}"),
        }
        });
    }
}

#[test]
#[ignore = "requires installed native helper, pinned generator, Rust compiler and lockfile"]
fn installed_selected_crate_universe_query_checks_pinned_tool_versions() {
    let generator = std::path::PathBuf::from(std::env::var_os("SLUG_RUNTIME_GENERATOR").unwrap());
    let rustc = std::path::PathBuf::from(std::env::var_os("SLUG_RUNTIME_RUSTC").unwrap());
    let lock = std::path::PathBuf::from(std::env::var_os("SLUG_RUNTIME_LOCKFILE").unwrap());
    let fixture = Fixture::new(&format!(
        r#"
def impl(ctx):
    generator=ctx.path('bin/cargo-bazel')
    ctx.download(url='file://{}',output=generator,sha256='482b82fc521cf3bbc5b4b3946198c0f273608ee63f1691c54c2e7efc3bece656',executable=True)
    ctx.file('config.json', '{{"generate_binaries":false,"generate_build_scripts":true,"rendering":{{"repository_name":"slug_crates","regen_command":"bazel sync","generate_cargo_toml_env_vars":true}}}}', executable=False)
    ctx.file('splicing.json', '{{"direct_packages":{{}},"manifests":{{}},"cargo_config":null,"resolver_version":"2"}}', executable=False)
    ctx.file('.cargo/config.toml', '[net]\noffline = true\n', executable=False)
    ctx.file('home/.cargo/config.toml', '[term]\ncolor = "never"\n', executable=False)
    marker=ctx.path(Label('//:marker')).dirname
    ctx.execute([generator, 'query', '--lockfile', marker.get_child('Cargo.Bazel.lock'),
        '--config', ctx.path('config.json'), '--splicing-manifest', ctx.path('splicing.json'),
        '--cargo', marker.get_child('bin/cargo'), '--rustc', marker.get_child('bin/rustc')],
        environment={{'HOME':str(ctx.path('home'))}})
ext=module_extension(implementation=impl)
"#,
        generator.display(),
    ));
    install_pinned_cargo(&fixture);
    let root = fixture.workspace.path();
    let fixture_lock = root.join("Cargo.Bazel.lock");
    copy_pinned(
        &lock,
        &fixture_lock,
        "4befcf0d3523d7918d7b2af2da50ca6aa2f0bf2454b4070924f4baae546d0b60",
    );
    // The fixture checksum binds the pinned lock data to the fixture's
    // config, splicing manifest and tool versions.
    let tracked_checksum = "758f7a636ed5af627605013cc927aeb20e08648be4109095f1e675a6d49f05bb";
    let fixture_checksum = "c79b066f7a8935d65e7bbb4e58ed3bdc4f7f13323fec0416c8b3a1c8dbf7f694";
    let content = fs::read_to_string(&fixture_lock).unwrap();
    assert_eq!(content.matches(tracked_checksum).count(), 1);
    let content = content.replacen(tracked_checksum, fixture_checksum, 1);
    assert_eq!(
        hex::encode(sha2::Sha256::digest(content.as_bytes())),
        "53d800d648a84b8b30ef762e64cabee4d649d13c0ecba56fff4a3744ba1ec801",
    );
    fs::write(&fixture_lock, content).unwrap();
    copy_pinned(
        &rustc,
        &root.join("bin/rustc"),
        "8d07143dd9a7558910b16eb445b4d4ed62cd4c4b365a451810e2ba0e1514995c",
    );
    let lib = rustc.parent().unwrap().join("../lib");
    for (name, digest) in [
        (
            "librustc_driver-d4d82e1262b18198.so",
            "ac4363517f407a8bef685eae9ee7f0c1a2b0c7bb4bd82e3bdb9a3b5b392cc423",
        ),
        (
            "libLLVM.so.21.1-rust-1.91.0-nightly",
            "21551a960d745c77ed6376642f4762932d513e9be8a1d86b04eb71606287af07",
        ),
    ] {
        copy_pinned(&lib.join(name), &root.join("lib").join(name), digest);
    }
    let policy = cargo_policy(
        &fixture.runtime,
        true,
        &["libz.so.1"],
        &[Path::new("/etc/malloc.conf")],
    );
    let tools = slug_loading_v2::SelectedExtensionToolSourcesKey::new(
        fixture.key.clone(),
        SelectedToolSourcesPolicy::new(
            &[
                SelectedToolOperand {
                    role: SelectedToolRole::Generator,
                    argument_index: 0,
                },
                SelectedToolOperand {
                    role: SelectedToolRole::Cargo,
                    argument_index: 9,
                },
                SelectedToolOperand {
                    role: SelectedToolRole::Rustc,
                    argument_index: 11,
                },
            ],
            ElfMetadataPolicy::default(),
        )
        .unwrap(),
    );
    let key = SelectedGuestNamespaceFactsKey::new(RuntimeSourceProfileKey::new(
        tools.requests_key().clone(),
    ));
    let view = fixture
        .runtime
        .prepare_selected_guest_namespace_view(key, Some(policy), Some(guest(11)))
        .unwrap();
    run_selected_view(&fixture, view, |result| {
        let workspace =
            result.unwrap_or_else(|error| panic!("selected generator query: {error:?}"));
        let (status, stdout, stderr) = process_output(workspace.result());
        assert_eq!(status, 0, "{}", String::from_utf8_lossy(stderr));
        assert!(stdout.is_empty());
        assert!(stderr.is_empty());
    });
}

fn proof_query(fixture: &Fixture) -> RootQueryCommandObservationKey {
    RootQueryCommandObservationKey::new(
        fixture.key.workspace().dupe(),
        "@proof//:value",
        QueryOrder::Auto,
        QueryPolicy::default(),
        QueryOutputCompletion::Standard,
    )
    .unwrap()
}

fn enable_ordinary_test_workspaces(fixture: &mut Fixture) {
    let resources = RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(512 << 20, 512, 8 << 30).unwrap(),
    )
    .unwrap();
    fixture
        .runtime
        .enable_general_repository_workspaces_for_test(
            resources,
            repository_workspace_retention_limits().unwrap(),
        )
        .unwrap();
}

#[derive(Clone)]
struct OrdinaryCheckpointWithObservation {
    root: RootQueryCommandObservationKey,
    path: Option<PathObservationDemand>,
}

#[async_trait]
impl NativeCommandRoot for OrdinaryCheckpointWithObservation {
    type Terminal = <RootQueryCommandObservationKey as NativeCommandRoot>::Terminal;

    async fn compute(
        &self,
        transaction: &mut dice::DiceTransaction,
    ) -> Result<slug_bzlmod_v2::SourcePreparationOutcome<Self::Terminal>, NativeDemandSessionError>
    {
        let mut outcome = NativeCommandRoot::compute(&self.root, transaction).await?;
        if let (Some(path), slug_bzlmod_v2::SourcePreparationOutcome::Need(needs)) =
            (&self.path, &mut outcome)
            && needs.only_selected_extension_process_request().is_some()
            && let slug_workspace_v2::PathOutcome::Need(paths) = transaction
                .compute(&slug_workspace_v2::PathObservationKey::new(path.clone()))
                .await
                .unwrap()
        {
            *needs = needs
                .try_union(&slug_bzlmod_v2::SourcePreparationNeeds::path(paths))
                .unwrap();
        }
        Ok(outcome)
    }
}

fn claimed_ordinary_checkpoint_fixture(with_observation: bool) -> Fixture {
    const SOURCE: &str = r#"
def _repo(ctx):
    ctx.file('BUILD.bazel', 'filegroup(name="value")')
repo = repository_rule(implementation=_repo)
def _ext(ctx):
    if type(ctx) != 'module_ctx':
        fail('the ordinary recorder must own the invocation')
    print('unfulfilled extension checkpoint')
    p = ctx.path('config').get_child('input')
    ctx.file(p, 'ordinary bytes', executable=False)
    repo(name='proof')
    ctx.execute(['generator', p])
    fail('the process has no result')
ext = module_extension(implementation=_ext)
"#;
    let mut fixture = Fixture::new(SOURCE);
    enable_ordinary_test_workspaces(&mut fixture);
    let runtime = &fixture.runtime;
    runtime.native_demand_sessions.take_trace();
    let request = NativeDemandRequestInputBundle {
        lockfile_mode: LockfileMode::Off,
        ..NativeDemandRequestInputBundle::normalized_initial()
    };
    let path = with_observation.then(|| {
        let path = fixture.workspace.path().join("checkpoint-observation");
        fs::write(&path, b"independent observation").unwrap();
        PathObservationDemand::new(
            PathObservationNamespace::Host,
            NormalizedAbsolutePath::new(path).unwrap(),
            PathObservationOperation::FileBytes,
        )
    });
    let mut claim = match runtime
        .drive_ordinary_extension_discovery(
            request,
            OrdinaryCheckpointWithObservation {
                root: proof_query(&fixture),
                path: path.clone(),
            },
            slug_bzlmod_v2::SelectedScratchPolicy::plain(),
        )
        .unwrap()
    {
        NativeCommandOutcome::Claimed(claim) => claim,
        _ => panic!("normal query must claim the demanded extension checkpoint"),
    };
    if let Some(path) = path {
        assert!(matches!(
            claim.guard.command().path_observations.get(&path).map(Arc::as_ref),
            Some(PathObservationResult::FileBytes(PathOperationResult::Present(bytes)))
                if bytes.as_ref() == b"independent observation"
        ));
    }
    assert!(claim.guard.attempt.is_none());
    assert!(claim.guard.command().owns_command_scope);
    let scope = claim
        .guard
        .command()
        .extension_discovery_scope()
        .unwrap()
        .clone();
    assert_eq!(scope.workspace(), fixture.key.workspace());
    let prefix = claim.observed.prefix();
    assert_eq!(prefix.owner(), fixture.key.owner());
    assert_eq!(prefix.process_index(), 0);
    assert!(prefix.predecessor().is_none());
    assert_eq!(
        prefix.process().arguments()[1].spelling(),
        "/__slug_module/config/input"
    );
    let mut files = prefix.seed_files();
    let (name, contents, mode) = files.next().unwrap();
    assert_eq!(
        (name, contents.bytes(), mode),
        ("config/input", b"ordinary bytes".as_slice(), 0o644)
    );
    assert!(files.next().is_none());
    drop(files);
    assert!(matches!(
        runtime.begin_native_demand_command(),
        Err(NativeDemandSessionError::Busy)
    ));
    assert!(
        !runtime
            .native_demand_sessions
            .take_trace()
            .contains(&NativeDemandTestTrace::MaterializerAccepted)
    );
    claim.guard.discard().unwrap();
    assert!(scope.check().is_err());
    drop(claim);
    assert_selected_process_input_revoked(&fixture);
    fixture.restored();
    fixture
}

#[cfg(feature = "installed-cquery-diagnostic")]
#[test]
fn child_preparation_rejects_mixed_claim_and_terminal_before_publication() {
    let mut fixture = Fixture::new(
        r#"
def _ext(ctx):
    p = ctx.path('config').get_child('input')
    ctx.execute(['generator', p])
ext = module_extension(implementation=_ext)
"#,
    );
    enable_ordinary_test_workspaces(&mut fixture);
    let runtime = &fixture.runtime;
    let start = || {
        runtime
            .start_child_preparation(NativeDemandRequestInputBundle {
                lockfile_mode: LockfileMode::Off,
                ..NativeDemandRequestInputBundle::normalized_initial()
            })
            .unwrap()
    };
    let path = fixture.workspace.path().join("other");
    fs::write(&path, b"unrelated observation").unwrap();
    let root = OrdinaryCheckpointWithObservation {
        root: proof_query(&fixture),
        path: Some(PathObservationDemand::new(
            PathObservationNamespace::Host,
            NormalizedAbsolutePath::new(path).unwrap(),
            PathObservationOperation::FileBytes,
        )),
    };
    assert!(matches!(
        runtime.drive_guarded_command_attempts(root, start(), None, None, None),
        Err(
            NativeDemandSessionError::SelectedExtensionCheckpointRefused {
                stage: "dispatch",
                ordinal: 0,
                ..
            }
        )
    ));
    fixture.replace(
        r#"
def _ext(ctx):
    print("no publication")
    fail("unexpected terminal")
ext = module_extension(implementation=_ext)
"#,
    );
    assert!(matches!(
        runtime.drive_guarded_command_attempts(proof_query(&fixture), start(), None, None, None),
        Err(NativeDemandSessionError::SelectedExtensionProcessRefused)
    ));
    let trace = runtime.native_demand_sessions.take_trace();
    assert_eq!(
        trace
            .iter()
            .filter(|e| **e == NativeDemandTestTrace::AttemptTransactionDroppedBeforeAbort)
            .count(),
        2
    );
    assert!(!trace.iter().any(|e| matches!(
        e,
        NativeDemandTestTrace::MaterializerAccepted
            | NativeDemandTestTrace::AcceptedSnapshotReplaced
            | NativeDemandTestTrace::OutputBufferMoved
    )));
    assert_selected_process_input_revoked(&fixture);
    let mut guard = start();
    let scope = guard.command().extension_discovery_scope().unwrap();
    assert_eq!(
        scope.check_network(),
        Err(source_service::SourceServiceError::NetworkDisabled)
    );
    guard.discard().unwrap();
    fixture.restored();
}

#[test]
fn ordinary_query_claims_the_live_extension_checkpoint() {
    claimed_ordinary_checkpoint_fixture(false);
}

#[test]
fn ordinary_query_observes_mixed_paths_before_claiming_the_extension_checkpoint() {
    claimed_ordinary_checkpoint_fixture(true);
}

#[test]
#[ignore = "actual compiled CLI and finite native workspace supervisor required"]
fn ordinary_query_accepts_process_free_extension_after_claim() {
    let fixture = claimed_ordinary_checkpoint_fixture(false);
    fixture.replace(
        r#"
def _repo(ctx):
    ctx.file('BUILD.bazel', 'filegroup(name="value")')
repo = repository_rule(implementation=_repo)
def _ext(ctx):
    print('completed ordinary extension')
    repo(name='proof')
ext = module_extension(implementation=_ext)
"#,
    );
    let request = NativeDemandRequestInputBundle {
        lockfile_mode: LockfileMode::Off,
        ..NativeDemandRequestInputBundle::normalized_initial()
    };
    let outcome = fixture
        .runtime
        .drive_ordinary_extension_discovery(
            request,
            proof_query(&fixture),
            slug_bzlmod_v2::SelectedScratchPolicy::plain(),
        )
        .unwrap();
    let NativeCommandOutcome::Complete(command) = outcome else {
        panic!("process-free extension must complete through the normal query");
    };
    let query = command.accepted.terminal().result();
    assert!(
        query
            .as_ref()
            .as_ref()
            .unwrap()
            .stdout()
            .contains("//:value")
    );
    assert_eq!(
        command.accepted.batches_for_test().iter().flat_map(|batch| batch.events()).filter(
            |event| matches!(event, EvaluationEvent::StarlarkPrint { text, .. } if text.as_str() == "completed ordinary extension")
        ).count(),
        1
    );
    assert_selected_process_input_revoked(&fixture);
}

#[test]
#[ignore = "requires the installed native helper, host GNU as/ld and a finite supervisor"]
fn installed_ordinary_extension_launches_claimed_checkpoint() {
    let input = tempfile::tempdir().unwrap();
    let elf = fs::read(assemble_selected_probe(input.path())).unwrap();
    let sha = hex::encode(sha2::Sha256::digest(&elf));
    let mut fixture = Fixture::new(&format!(
        r#"
def _repo(ctx):
    ctx.file('BUILD.bazel', 'filegroup(name="value")')
repo = repository_rule(implementation=_repo)
def _ext(ctx):
    marker_label = Label('//:marker')
    ctx.watch(marker_label)
    marker = ctx.path(marker_label)
    tool = ctx.path('bin').get_child('generator')
    ctx.download(url='https://selected-generator.invalid/generator', output=tool, sha256='{sha}', executable=True)
    result = ctx.path('result')
    ctx.file(result, 'replacement', executable=False)
    repo(name='proof')
    ctx.execute([tool, result, 'replay', marker])
    fail('the process result has not been replayed')
ext = module_extension(implementation=_ext)
"#
    ));
    enable_ordinary_test_workspaces(&mut fixture);
    fs::write(fixture.workspace.path().join("marker"), b"delta").unwrap();
    let runtime = &fixture.runtime;
    let request = NativeDemandRequestInputBundle {
        lockfile_mode: LockfileMode::Off,
        runtime_sources: Some(host_leaf_policy(runtime, &[], &[], &[])),
        guest_namespace: Some(
            guest(11)
                .with_label_data(slug_bzlmod_v2::GuestLabelDataPolicy::IssuedFileLeaves {
                    max_witnesses: 8,
                })
                .unwrap(),
        ),
        archive_distdirs: crate::runtime::ArchiveDistdirPolicy::from_request(
            fixture.workspace.path(),
            &[input.path().to_str().unwrap().to_owned()],
        )
        .unwrap(),
        ..NativeDemandRequestInputBundle::normalized_initial()
    };
    let NativeCommandOutcome::Claimed(claim) = runtime
        .drive_ordinary_extension_discovery(
            request,
            proof_query(&fixture),
            slug_bzlmod_v2::SelectedScratchPolicy::plain(),
        )
        .unwrap()
    else {
        panic!("query must claim the extension checkpoint before its first execute");
    };
    let scope = claim
        .guard
        .command()
        .extension_discovery_scope()
        .unwrap()
        .clone();
    let writer = claim.guard.command().repository_session;
    let expected = claim.observed.dupe();
    let mut active = claim
        .prepare(selected_tool_source::tests::key(&fixture).policy())
        .unwrap();
    assert_eq!(active.guard.command().repository_session, writer);
    assert!(Arc::ptr_eq(
        active.guard.command().extension_discovery_scope().unwrap(),
        &scope,
    ));
    let tools = active.view().facts().profile().tool_sources();
    assert_eq!(tools.prefix(), &expected);
    assert!(
        tools
            .prefix()
            .label_sources()
            .iter()
            .any(|label| label.is_process_input())
    );
    let (_, binary, mode) = tools
        .prefix()
        .prefix()
        .seed_files()
        .find(|(name, _, _)| *name == "bin/generator")
        .unwrap();
    assert_eq!((binary.bytes(), mode), (elf.as_slice(), 0o755));
    assert!(binary.download().is_some());
    assert!(tools.sources().next().unwrap().scratch_result().is_some());

    let observation = active.execute_native_selected_view(None, false).unwrap();
    observation.check_scope(&scope, &|| true).unwrap();
    assert_eq!(observation.result().prefix(), expected.prefix());
    assert_eq!(
        process_output(observation.result()),
        (23, b"replacement".as_slice(), b"".as_slice())
    );
    drop(observation);
    active.discard().unwrap();
    assert!(scope.check().is_err());
    assert_selected_process_input_revoked(&fixture);
    fixture.restored();
}

const ORDINARY_REPLAY_EXTENSION: &str = r#"
def _repo(ctx):
    ctx.file('BUILD.bazel', "exports_files(['value'])\n", executable=False)
    ctx.file('value', ctx.attr.value, executable=False)
    if ctx.attr.inputs:
        ctx.file('inputs.bzl', "deps = ['@other//:value']\n", executable=False)
repo = repository_rule(implementation=_repo, attrs={'value': attr.string(), 'inputs': attr.bool()})

def _tool(ctx):
    tool = ctx.path('bin').get_child('generator')
    ctx.download(url='https://selected-generator.invalid/generator', output=tool, sha256='{sha}', executable=True)
    return tool

def _data_label(ctx):
    for mod in ctx.modules:
        for tag in mod.tags.data:
            return tag.file
    fail('missing generated data input')

def _proof(ctx):
    label = Label('//:marker')
    ctx.watch(label)
    tool = _tool(ctx)
    result = ctx.path('result')
    ctx.file(result, 'first', executable=False)
    ctx.file('discard', 'removed', executable=False)
    marker = ctx.path(label)
    first = ctx.execute([tool, marker, 'write', result, ctx.path('fresh')])
    if first.return_code != 37 or first.stdout != 'certified' or first.stderr != 'certified':
        fail('first process result changed')
    body = ctx.read(result)
    if body != 'certified' or ctx.read('output/final', watch='no') != body or ctx.read(marker) != body:
        fail('process output tree changed')
    ctx.file(result, 'replacement', executable=False)
    second = ctx.execute([tool, result, 'replay', ctx.path(_data_label(ctx))])
    if second.return_code != 23 or second.stdout != 'replacement' or second.stderr:
        fail('second process result changed')
    repo(name='proof', value=second.stdout + ':' + body, inputs=True)
    print('ordinary proof completed')

def _other(ctx):
    tool = _tool(ctx)
    result = ctx.path('result')
    ctx.file(result, 'replacement', executable=False)
    completed = ctx.execute([tool, result, 'replay', ctx.path(Label('//:next_marker'))])
    if completed.return_code != 23 or completed.stdout != 'replacement' or completed.stderr:
        fail('other process result changed')
    repo(name='other', value=completed.stdout)
    print('ordinary other completed')

def _data(ctx):
    repo(name='data', value='delta')

ext = module_extension(implementation=_proof, tag_classes={'data': tag_class(attrs={'file': attr.label(mandatory=True)})})
other_ext = module_extension(implementation=_other)
data_ext = module_extension(implementation=_data)
"#;

fn configured_deps_root(runtime: &WorkspaceRuntime, label: &str) -> CqueryCommandRoot {
    let host = runtime.process_host.default_configuration_inputs().unwrap();
    CqueryCommandRoot {
        expression: QueryExpression::parse(&format!("deps({label})")).unwrap(),
        workspace: runtime.repository_materializer.workspace().dupe(),
        base_configuration: ConfigurationKey::from_slug(
            SlugConfiguration::default_target(&host).unwrap(),
        ),
        configuration_overlay: CommandConfigurationOverlay::new(Arc::from([])),
        roots: Arc::from([CqueryRootTarget {
            requested: Arc::from(label),
            canonical: CanonicalLabel::parse(&format!("@@{label}")).unwrap(),
        }]),
        literal_roots: Arc::from([(Arc::from(label), 0)]),
        include_implicit: false,
        include_tool: true,
    }
}

#[test]
#[ignore = "requires the installed native helper, host GNU as/ld and a finite supervisor"]
fn installed_ordinary_extension_replays_successors_and_accepts_two_owners() {
    ordinary_extension_replay(
        false,
        |fixture| {
            RootQueryCommandObservationKey::new(
                fixture.key.workspace().dupe(),
                "deps(//use:value)",
                QueryOrder::Auto,
                QueryPolicy::default(),
                QueryOutputCompletion::Standard,
            )
            .unwrap()
        },
        |terminal| {
            terminal
                .result()
                .as_ref()
                .as_ref()
                .map(|output| output.stdout())
                .map_err(ToString::to_string)
        },
    );
}

#[test]
#[ignore = "requires the installed native helper, host GNU as/ld and a finite supervisor"]
fn installed_ordinary_extension_replays_configured_query() {
    ordinary_extension_replay(
        true,
        |fixture| configured_deps_root(&fixture.runtime, "//use:value"),
        |terminal| {
            terminal
                .as_ref()
                .as_ref()
                .map(|output| output.starlark_label_stdout())
                .map_err(ToString::to_string)
        },
    );
}

#[derive(Clone)]
struct LateHostEdit<R: NativeCommandRoot> {
    root: R,
    marker: std::path::PathBuf,
    edited: Arc<AtomicBool>,
    refresh_pressure: Arc<Mutex<Option<ImageDescriptorReservation>>>,
    terminal_labels: fn(&R::Terminal) -> Result<String, String>,
}

#[async_trait]
impl<R: NativeCommandRoot + Sync> NativeCommandRoot for LateHostEdit<R> {
    type Terminal = R::Terminal;

    fn observations<'a>(&self, terminal: &'a Self::Terminal) -> Option<&'a PathObservationEpoch> {
        self.root.observations(terminal)
    }

    fn observed_selection_association(&self) -> ObservedSelectionAssociation {
        self.root.observed_selection_association()
    }

    fn allows_empty_terminal(&self) -> bool {
        self.root.allows_empty_terminal()
    }

    fn allows_unavailable_terminal_roots(&self, terminal: &Self::Terminal) -> bool {
        self.root.allows_unavailable_terminal_roots(terminal)
    }

    fn complete<'a>(
        &'a self,
        terminal: &'a mut Self::Terminal,
        context: NativeCommandCompletionContext<'a, '_>,
    ) -> impl std::future::Future<Output = Result<(), NativeDemandSessionError>> + 'a {
        async move {
            self.root.complete(terminal, context).await?;
            if !self.edited.swap(true, Ordering::Relaxed) {
                assert!(!(self.terminal_labels)(terminal).unwrap().is_empty());
                assert_eq!(fs::read(&self.marker).unwrap(), b"certified");
                fs::write(&self.marker, b"CERTIFIED").unwrap();
            }
            Ok(())
        }
    }

    async fn compute(
        &self,
        transaction: &mut dice::DiceTransaction,
    ) -> Result<slug_bzlmod_v2::SourcePreparationOutcome<Self::Terminal>, NativeDemandSessionError>
    {
        drop(self.refresh_pressure.lock().unwrap().take());
        self.root.compute(transaction).await
    }
}

fn pressure_first_ordinary_refresh(
    active: &mut ActiveSelectedExtension<'_>,
    replay: &SelectedProcessReplay,
) -> (ImageDescriptorReservation, PathObservationEpoch) {
    let input = active
        .guard
        .command()
        .selected_extension_process
        .as_ref()
        .unwrap()
        .dupe();
    assert!(!input.has_ordinary_replay());
    // Retire the finished tool proof before measuring headroom. Installing the
    // same Discover input leaves the real replay advancement to resume_ordinary.
    ActiveSelectedExtension::install_process_input(&mut active.guard, input).unwrap();
    let command = active.guard.command();
    let resources = &command.runtime.scratch_resources;
    let budget = resources.descriptor_budget();
    let prior = command.path_observations.dupe();
    let raw = || {
        prior
            .observations()
            .keys()
            .filter(|demand| !matches!(demand.operation(), PathObservationOperation::InputImage(_)))
    };
    let advanced = command
        .selected_extension_process
        .as_ref()
        .unwrap()
        .advance_ordinary(replay.records().unwrap(), resources)
        .unwrap();
    let refresh =
        selected_scratch_source::reserve_raw_refresh(command, "observe_raw", raw()).unwrap();
    let demands = raw().cloned().collect::<Vec<_>>();
    assert!(
        !demands.is_empty(),
        "warm selected replay must refresh raw rows"
    );
    // Leave slack after one charge and prove the former second charge would
    // already fail under those conditions. Keep the prior image owners live.
    let slack = refresh.charged_bytes() / 2;
    let pressure = budget
        .try_reserve(
            (budget.limit_bytes() - budget.used_bytes())
                .checked_sub(slack)
                .unwrap(),
        )
        .unwrap();
    assert!(matches!(
        input_image_bridge::image_batch_credit(command, &demands),
        Err(NativeDemandSessionError::InputImage(
            input_image::InputImageCaptureError::DescriptorBudget(
                ImageDescriptorBudgetError::ResourceLimit,
            ),
        ))
    ));
    drop(demands);
    drop(refresh);
    drop(advanced);
    (pressure, prior)
}

fn ordinary_extension_replay<R: NativeCommandRoot + Sync>(
    configured: bool,
    root: impl FnOnce(&Fixture) -> R,
    terminal_labels: fn(&R::Terminal) -> Result<String, String>,
) {
    let input = tempfile::tempdir().unwrap();
    // The relative path makes this same probe usable in Bazel's working directory.
    let probe = PROBE.replace("/__slug_module/output", "output");
    let elf = assemble_probe_source(input.path(), &probe);
    let sha = hex::encode(sha2::Sha256::digest(fs::read(elf).unwrap()));
    let mut fixture = Fixture::new(&ORDINARY_REPLAY_EXTENSION.replace("{sha}", &sha));
    enable_ordinary_test_workspaces(&mut fixture);
    let workspace = fixture.workspace.path();
    fs::OpenOptions::new()
        .append(true)
        .open(workspace.join("MODULE.bazel"))
        .unwrap()
        .write_all(
            b"o=use_extension('//:ext.bzl','other_ext')\nuse_repo(o, 'other')\n\
              d=use_extension('//:ext.bzl','data_ext')\nuse_repo(d, 'data')\n\
              e.data(file='@data//:value')\n",
        )
        .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        "exports_files(['marker', 'next_marker'])\n",
    )
    .unwrap();
    fs::write(workspace.join("marker"), b"certified").unwrap();
    fs::write(workspace.join("next_marker"), b"delta").unwrap();
    fs::write(
        workspace.join("platforms/host/BUILD.bazel"),
        "exports_files(['constraints.bzl'])\nplatform(name='host', visibility=['//visibility:public'])\n",
    )
    .unwrap();
    fs::create_dir(workspace.join("use")).unwrap();
    fs::write(
        workspace.join("use/BUILD.bazel"),
        "load('@proof//:inputs.bzl', 'deps')\nfilegroup(name='value', srcs=deps)\n",
    )
    .unwrap();

    let runtime = &fixture.runtime;
    let request = NativeDemandRequestInputBundle {
        lockfile_mode: LockfileMode::Off,
        runtime_sources: Some(host_leaf_policy(runtime, &[], &[], &[])),
        guest_namespace: Some(
            guest(11)
                .with_label_data(slug_bzlmod_v2::GuestLabelDataPolicy::IssuedFileLeaves {
                    max_witnesses: 8,
                })
                .unwrap(),
        ),
        archive_distdirs: crate::runtime::ArchiveDistdirPolicy::from_request(
            workspace,
            &[input.path().to_str().unwrap().to_owned()],
        )
        .unwrap(),
        ..NativeDemandRequestInputBundle::normalized_initial()
    };
    let query = root(&fixture);
    let tool_policy = selected_tool_source::tests::key(&fixture).policy();
    runtime.native_demand_sessions.take_trace();
    let unpublished = || {
        assert!(
            !runtime
                .native_demand_sessions
                .take_trace()
                .contains(&NativeDemandTestTrace::MaterializerAccepted)
        );
    };
    let NativeCommandOutcome::Claimed(first) = runtime
        .drive_ordinary_extension_discovery(request.clone(), query.clone(), *fixture.key.policy())
        .unwrap_or_else(|error| panic!("ordinary initial claim: {error:#?}"))
    else {
        panic!("the query must stop at the proof extension's first Execute");
    };
    let scope = first
        .guard
        .command()
        .extension_discovery_scope()
        .unwrap()
        .clone();
    let writer = first.guard.command().repository_session;
    let prefix = first.observed.prefix();
    assert_eq!(prefix.owner(), fixture.key.owner());
    assert_eq!(prefix.process_index(), 0);
    unpublished();
    let mut first = first.prepare(tool_policy).unwrap();
    let mut observation = first.execute_native_selected_view(None, true).unwrap();
    assert_eq!(
        process_output(observation.result()),
        (37, b"certified".as_slice(), b"certified".as_slice())
    );
    assert_eq!(
        observation
            .result()
            .entry("output/final")
            .unwrap()
            .blob()
            .unwrap()
            .bytes(),
        b"certified"
    );
    let mut first_replay = first
        .authorize_selected_process_replay(&mut observation, None)
        .unwrap();

    let second = match first
        .resume_ordinary(query.clone(), &first_replay)
        .unwrap_or_else(|error| panic!("ordinary successor claim: {:.512}", error.to_string()))
    {
        NativeCommandOutcome::Claimed(second) => second,
        NativeCommandOutcome::Complete(done) => {
            match terminal_labels(done.accepted.terminal_for_test()) {
                Ok(labels) => {
                    panic!("query completed before the second Execute with labels {labels:.512}")
                }
                Err(error) => panic!("query failed before the second Execute: {error:.512}"),
            }
        }
        NativeCommandOutcome::Prepared(_) => {
            panic!("the second Execute requires a claimed checkpoint")
        }
    };
    let prefix = second.observed.prefix();
    assert_eq!(prefix.owner(), fixture.key.owner());
    assert_eq!(prefix.process_index(), 1);
    assert_eq!(prefix.predecessor(), Some(observation.result()));
    assert_eq!(second.guard.command().repository_session, writer);
    unpublished();
    let mut second = second.prepare(tool_policy).unwrap();
    let data_label = CanonicalLabel::parse("@@+data_ext+data//:value").unwrap();
    let data = second.view().facts().data_sources().unwrap();
    let data_request = data
        .requests()
        .requests()
        .find(|request| request.selection().recipe().label() == &data_label)
        .expect("the successor must use the process-free extension's generated label");
    assert!(data.sources().any(|source| {
        source.occurrence_index() == data_request.occurrence_index()
            && source.leaf_image().is_some()
    }));
    let mut observation = second
        .execute_native_selected_view(Some(&mut first_replay), false)
        .unwrap();
    assert_eq!(
        process_output(observation.result()),
        (23, b"replacement".as_slice(), b"".as_slice())
    );
    let proof_replay = second
        .authorize_selected_process_replay(&mut observation, Some(&first_replay))
        .unwrap();

    let other = match second
        .resume_ordinary(query.clone(), &proof_replay)
        .unwrap_or_else(|error| panic!("ordinary independent owner claim: {error:#?}"))
    {
        NativeCommandOutcome::Claimed(other) => other,
        NativeCommandOutcome::Complete(done) => panic!(
            "the generated inputs must select the other extension before acceptance: {:#?}",
            terminal_labels(done.accepted.terminal_for_test())
        ),
        NativeCommandOutcome::Prepared(_) => panic!("independent owner requires its own claim"),
    };
    let prefix = other.observed.prefix();
    assert_ne!(prefix.owner(), fixture.key.owner());
    assert_eq!(prefix.process_index(), 0);
    assert!(prefix.predecessor().is_none());
    assert_eq!(other.guard.command().repository_session, writer);
    // The proof repository has been resolved to load the other owner's target,
    // while the Discover input still contains only the two proof executions.
    let replay_memo = other
        .guard
        .command()
        .extension_replay_memo
        .as_ref()
        .expect("ordinary command owns a replay memo");
    let (admitted, pure_reuses) = replay_memo.counts();
    let certificate_hits = replay_memo.certificate_hits();
    assert!(
        admitted > 0 && pure_reuses > 0 && certificate_hits > 0,
        "proof must reuse its pure result and lowered certificate before the other Execute ({admitted} admissions, {pure_reuses} pure reuses, {certificate_hits} certificate hits)"
    );
    unpublished();
    let mut other = other.prepare(tool_policy).unwrap();
    let mut observation = other.execute_native_selected_view(None, true).unwrap();
    assert_eq!(
        process_output(observation.result()),
        (23, b"replacement".as_slice(), b"".as_slice())
    );
    let other_replay = other
        .authorize_selected_process_replay(&mut observation, None)
        .unwrap();

    let NativeCommandOutcome::Complete(result) = other
        .resume_ordinary(query.clone(), &other_replay)
        .unwrap_or_else(|error| panic!("ordinary terminal replay: {error:#?}"))
    else {
        panic!("all three process results must yield the original query terminal");
    };
    if configured {
        assert!(
            result.terminal_root_count > 1,
            "configured acceptance must exercise multiple terminal roots"
        );
    }
    let stdout = terminal_labels(result.accepted.terminal_for_test()).unwrap();
    let mut labels = stdout.lines().collect::<Vec<_>>();
    labels.sort_unstable();
    let root_label = if configured {
        "@@//use:value"
    } else {
        "//use:value"
    };
    let mut expected = [root_label, "@@+other_ext+other//:value"];
    expected.sort_unstable();
    assert_eq!(labels, expected);
    for expected in ["ordinary proof completed", "ordinary other completed"] {
        assert_eq!(result.accepted.batches_for_test().iter().flat_map(slug_events_v2::EventBatch::events)
            .filter(|event| matches!(event, EvaluationEvent::StarlarkPrint { text, .. } if text == expected)).count(), 1);
    }
    let trace = runtime.native_demand_sessions.take_trace();
    assert!(trace.contains(&NativeDemandTestTrace::MaterializerAccepted));
    if configured {
        assert!(trace.contains(&NativeDemandTestTrace::CompletedRootClosureSelected));
    }
    let native = runtime.native_demand_sessions.state.lock().unwrap();
    for (name, expected) in [
        ("+ext+proof", b"replacement:certified".as_slice()),
        ("+other_ext+other", b"replacement".as_slice()),
        ("+data_ext+data", b"delta".as_slice()),
    ] {
        let entry = native
            .accepted
            .repository_results
            .entry_for_repository(&slug_identity_v2::CanonicalRepoName::new(name).unwrap())
            .unwrap_or_else(|| panic!("missing accepted repository {name}"));
        let slug_bzlmod_v2::RepositoryMaterializationResult::Success(
            slug_bzlmod_v2::RepositoryMaterializationSuccess::Immutable {
                generation_root, ..
            },
        ) = &entry.result
        else {
            panic!(
                "expected immutable publication for {name}: {:?}",
                entry.result
            );
        };
        match &entry.request.kind {
            slug_bzlmod_v2::RepositoryMaterializationKind::GeneratedFileEffects(_) => {
                assert_eq!(fs::read(generation_root.join("value")).unwrap(), expected);
            }
            slug_bzlmod_v2::RepositoryMaterializationKind::GeneralWorkspace(realization) => {
                let node = realization.final_state().entry("value").unwrap().node();
                let slug_bzlmod_v2::RepositoryWorkspaceNode::File(body) = node else {
                    panic!("expected an accepted value file for {name}");
                };
                let mut bytes = vec![0; expected.len()];
                assert_eq!(body.len(), bytes.len());
                assert!(body.copy_into(0, &mut bytes));
                assert_eq!(bytes, expected);
            }
            kind => panic!("unexpected accepted request for {name}: {kind:?}"),
        }
    }
    let accepted_paths = native.accepted.path_observations.dupe();
    let accepted_repositories = native.accepted.repository_results.dupe();
    drop(native);
    assert!(scope.check().is_err());
    assert!(proof_replay.records().is_err());
    assert!(other_replay.records().is_err());
    assert_selected_process_input_revoked(&fixture);
    ordinary_bazel::check(&fixture, input.path(), configured);

    let NativeCommandOutcome::Claimed(warm) = runtime
        .drive_ordinary_extension_discovery(request, query.clone(), *fixture.key.policy())
        .unwrap_or_else(|error| panic!("warm ordinary initial claim: {error:#?}"))
    else {
        panic!("a warm command must still claim its own first Execute");
    };
    assert_eq!(warm.observed.prefix().owner(), fixture.key.owner());
    assert_eq!(warm.observed.prefix().process_index(), 0);
    let mut warm = warm.prepare(tool_policy).unwrap();
    let mut observation = warm.execute_native_selected_view(None, true).unwrap();
    assert_eq!(observation.result().stdout(), b"certified");
    let replay = warm
        .authorize_selected_process_replay(&mut observation, None)
        .unwrap();
    let work_deadline = replay.command_scope().work_deadline();
    let marker = workspace.join("marker");
    let resumed = if configured {
        let (pressure, prior) = pressure_first_ordinary_refresh(&mut warm, &replay);
        let late_query = LateHostEdit {
            root: query,
            marker: marker.clone(),
            edited: Arc::new(AtomicBool::new(false)),
            refresh_pressure: Arc::new(Mutex::new(Some(pressure))),
            terminal_labels,
        };
        let mut resumed = warm.resume_ordinary(late_query.clone(), &replay);
        drop(prior);
        let resume_error = resumed.as_ref().err().map(ToString::to_string);
        assert!(
            late_query.refresh_pressure.lock().unwrap().is_none(),
            "warm Execute replay did not reach graph computation under descriptor pressure: {:.512}",
            resume_error.as_deref().unwrap_or("no error")
        );
        for process_index in [1, 0] {
            let claim = match resumed {
                Ok(NativeCommandOutcome::Claimed(claim)) => claim,
                other => {
                    resumed = other;
                    break;
                }
            };
            assert_eq!(claim.observed.prefix().process_index(), process_index);
            let mut predecessor = claim.predecessor().unwrap();
            let mut active = claim.prepare(tool_policy).unwrap();
            let mut observation = active
                .execute_native_selected_view(predecessor.as_mut(), true)
                .unwrap();
            let next = active
                .authorize_selected_process_replay(&mut observation, predecessor.as_ref())
                .unwrap();
            resumed = active.resume_ordinary(late_query.clone(), &next);
        }
        assert!(
            late_query.edited.load(Ordering::Relaxed),
            "configured replay must reach terminal completion before editing the watched source"
        );
        resumed
    } else {
        fs::write(&marker, b"CERTIFIED").unwrap();
        warm.resume_ordinary(query, &replay)
    };
    fs::write(&marker, b"certified").unwrap();
    let refusal = match resumed {
        Err(refusal) => refusal,
        Ok(NativeCommandOutcome::Complete(done)) => panic!(
            "changed watched source reached terminal acceptance: {:#?}",
            terminal_labels(done.accepted.terminal_for_test())
        ),
        Ok(NativeCommandOutcome::Claimed(_)) | Ok(NativeCommandOutcome::Prepared(_)) => {
            panic!("changed watched source reached a successor process")
        }
    };
    assert!(Instant::now() < work_deadline, "{refusal:#?}");
    unpublished();
    assert!(replay.command_scope().check().is_err());
    assert!(replay.records().is_err());
    drop(replay);
    assert_selected_process_input_revoked(&fixture);
    {
        let native = runtime.native_demand_sessions.state.lock().unwrap();
        assert_eq!(native.accepted.path_observations, accepted_paths);
        assert_eq!(native.accepted.repository_results, accepted_repositories);
    }
    let preflight = runtime.begin_native_demand_command().unwrap();
    NativeDemandAbortGuard::new(preflight.into_command())
        .discard()
        .unwrap();
}

fn prepare_first_from_query<'a>(
    fixture: &'a Fixture,
    request: &NativeDemandRequestInputBundle,
    scope: &Arc<SourceServiceScope>,
) -> super::super::ActiveSelectedExtension<'a> {
    let runtime = &fixture.runtime;
    let discover = || {
        let checkpoint = runtime
            .discover_selected_extension_checkpoint(
                request.clone(),
                proof_query(fixture),
                fixture.key.clone(),
                scope,
            )
            .unwrap();
        assert_selected_process_input_revoked(fixture);
        checkpoint
    };
    let observed = discover();
    assert_eq!(
        observed.observed.inherited_environment(),
        &request.repository_environment
    );
    fixture.restored();
    let marker = fixture.workspace.path().join("marker");
    fs::write(&marker, "changed").unwrap();
    let changed = discover();
    assert_eq!(changed.observed.prefix(), observed.observed.prefix());
    assert_ne!(changed.observed, observed.observed);
    assert!(matches!(
        runtime.prepare_selected_guest_namespace_checkpoint(key(fixture), &observed),
        Err(NativeDemandSessionError::SelectedExtensionProcessRefused)
    ));
    fs::write(&marker, "marker").unwrap();
    let restored = discover();
    assert_eq!(restored.observed.prefix(), observed.observed.prefix());
    let active = runtime
        .prepare_selected_extension_first_active(
            request.clone(),
            proof_query(fixture),
            key(fixture),
            scope,
        )
        .expect("fresh post-restoration checkpoint");
    let view = active.view();
    assert_eq!(
        view.facts().profile().tool_sources().prefix(),
        &restored.observed,
    );
    let workspace = fixture.key.workspace().dupe();
    let resources = scope.command_resources().unwrap();
    let foreign_scope = SourceServiceScope::new_command(
        workspace.dupe(),
        scope.work_deadline(),
        scope.cleanup_deadline(),
        SourceServiceLimits::default(),
        resources.clone(),
    )
    .unwrap();
    let foreign = RepositoryWorkspaceCommand::new(
        workspace,
        2,
        slug_bzlmod_v2::RepositoryWorkspaceRetentionLimits::new(1, 1 << 20, 1 << 20).unwrap(),
        resources.clone(),
        foreign_scope,
        &|| true,
    )
    .unwrap();
    runtime.runtime.block_on(async {
        let scratch = foreign
            .initialize_selected_scratch(restored.observed.dupe(), &|| true)
            .await
            .unwrap();
        assert!(matches!(
            foreign
                .install_selected_runtime(&scratch, view.dupe(), &|| true)
                .await,
            Err(PhysicalRootError::Reservation)
        ));
    });
    active
}

/// Drive the normal query, certificate and materializer with the just-reaped
/// records. The generated file is read only after native command acceptance.
fn verify_selected_publication(
    fixture: &Fixture,
    request: &NativeDemandRequestInputBundle,
    incomplete: &crate::runtime::repository_physical_root::SelectedProcessReplay,
    complete: &crate::runtime::repository_physical_root::SelectedProcessReplay,
) {
    let runtime = &fixture.runtime;
    let key = proof_query(fixture);
    let ordinary = || runtime.drive_command(request.clone(), key.clone()).unwrap();
    let completion_count = |query: &DrivenCommand<ObservedRootQueryCommand>| {
        query.accepted.batches_for_test().iter()
            .flat_map(slug_events_v2::EventBatch::events)
            .filter(|event| matches!(event, slug_events_v2::EvaluationEvent::StarlarkPrint { text, .. } if text == "selected-replay-completed"))
            .count()
    };
    let generated = || {
        runtime
            .native_demand_sessions
            .state
            .lock()
            .unwrap()
            .accepted
            .repository_results
            .borrowed_entries(fixture.key.workspace(), 128)
            .unwrap()
            .filter(|entry| {
                matches!(
                    entry.request.kind,
                    slug_bzlmod_v2::RepositoryMaterializationKind::GeneratedFileEffects(_)
                )
            })
            .map(|entry| entry.result.clone())
            .collect::<Vec<_>>()
    };
    let warm = ordinary();
    assert!(warm.accepted.terminal_for_test().result().as_ref().is_err());
    assert!(generated().is_empty());
    let first = slug_bzlmod_v2::SourcePreparationNeeds::selected_extension_process(
        incomplete.records().unwrap().result().prefix().dupe(),
    );
    let second = slug_bzlmod_v2::SourcePreparationNeeds::selected_extension_process(
        complete.records().unwrap().result().prefix().dupe(),
    );
    assert_eq!(first.try_union(&first).unwrap(), first);
    assert!(matches!(
        first.try_union(&second),
        Err(slug_bzlmod_v2::SourcePreparationNeedsError::ConflictingSelectedExtensionProcess)
    ));
    assert!(matches!(
        runtime.discover_selected_extension_checkpoint(
            request.clone(),
            key.clone(),
            fixture.key.after_process().unwrap(),
            incomplete.command_scope(),
        ),
        Err(NativeDemandSessionError::SelectedExtensionProcessRefused)
    ));
    let partial = runtime.drive_selected_extension_replay(request.clone(), key.clone(), incomplete);
    assert!(
        matches!(
            partial,
            Err(NativeDemandSessionError::Effect(
                CommandEffectError::Closure(dice::ActivationClosureError::Dirty { .. },)
            ))
        ),
        "an incomplete invocation must leave no publishable activation closure: {partial:?}"
    );
    assert!(generated().is_empty());
    let finished = runtime
        .drive_selected_extension_replay(request.clone(), key.clone(), complete)
        .unwrap();
    let output = finished
        .accepted
        .terminal_for_test()
        .result()
        .as_ref()
        .as_ref()
        .unwrap_or_else(|error| panic!("terminal selected publication: {error:?}"));
    assert_eq!(output.stdout(), "@proof//:value\n");
    assert_eq!(completion_count(&finished), 1);
    let roots = generated();
    let [
        slug_bzlmod_v2::RepositoryMaterializationResult::Success(
            slug_bzlmod_v2::RepositoryMaterializationSuccess::Immutable {
                generation_root, ..
            },
        ),
    ] = roots.as_slice()
    else {
        panic!("expected one accepted immutable generated repository, got {roots:?}");
    };
    assert_eq!(
        fs::read(generation_root.join("value")).unwrap(),
        b"replacement:certified:marker"
    );
    let revoked = ordinary();
    assert!(
        revoked
            .accepted
            .terminal_for_test()
            .result()
            .as_ref()
            .is_err()
    );
    assert_eq!(completion_count(&revoked), 0);

    // Reusing the old process record must fail after an equal-length edit.
    let marker = fixture.workspace.path().join("marker");
    fs::write(&marker, "MARKER").unwrap();
    let changed = runtime.drive_selected_extension_replay(request.clone(), key, complete);
    assert!(
        matches!(
            changed,
            Err(NativeDemandSessionError::Effect(
                CommandEffectError::Closure(
                    dice::ActivationClosureError::UnavailableRoot { .. }
                        | dice::ActivationClosureError::Dirty { .. },
                )
            ))
        ),
        "changed Label body must prevent publication: {changed:?}"
    );
    assert!(generated().is_empty());
    fs::write(&marker, "marker").unwrap();
}

fn assert_selected_process_input_revoked(fixture: &Fixture) {
    fixture.runtime.runtime.block_on(async {
        let mut transaction = fixture.runtime.dice.updater().commit().await;
        let input =
            slug_loading_v2::SelectedExtensionProcessInputKey::new(fixture.key.workspace().dupe());
        assert!(transaction.compute(&input).await.unwrap().is_none());
    });
}

fn process_output(result: &slug_bzlmod_v2::SelectedScratchProcessResult) -> (i32, &[u8], &[u8]) {
    (result.return_code(), result.stdout(), result.stderr())
}

fn run_selected(
    fixture: &Fixture,
    policy: &RuntimeSourceDeclarationPolicy,
    verify: impl FnOnce(
        Result<
            crate::runtime::repository_physical_root::SelectedProcessObservation,
            PhysicalRootError,
        >,
    ),
) {
    let view = prepare(fixture, policy, guest(11));
    run_selected_view(fixture, view, verify);
}

fn run_selected_view(
    fixture: &Fixture,
    view: PreparedGuestNamespaceViewLease,
    verify: impl FnOnce(
        Result<
            crate::runtime::repository_physical_root::SelectedProcessObservation,
            PhysicalRootError,
        >,
    ),
) {
    run_selected_command(
        fixture,
        false,
        |_| (view, ()),
        |_, result, ()| {
            fixture.restored();
            verify(result);
        },
    )
}

fn run_selected_command<State>(
    fixture: &Fixture,
    keep_base: bool,
    prepare: impl FnOnce(&Arc<SourceServiceScope>) -> (PreparedGuestNamespaceViewLease, State),
    verify: impl FnOnce(
        &RepositoryWorkspaceCommand,
        Result<
            crate::runtime::repository_physical_root::SelectedProcessObservation,
            PhysicalRootError,
        >,
        State,
    ),
) {
    let workspace = fixture.key.workspace().clone();
    let resources = RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(128 << 20, 256, 5 << 30).unwrap(),
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(24);
    let scope = SourceServiceScope::new_command(
        workspace.clone(),
        deadline,
        deadline + Duration::from_secs(3),
        SourceServiceLimits {
            allow_network: false,
            ..SourceServiceLimits::default()
        },
        resources.clone(),
    )
    .unwrap();
    let command = RepositoryWorkspaceCommand::new(
        workspace,
        1,
        slug_bzlmod_v2::RepositoryWorkspaceRetentionLimits::new(1, 1 << 20, 1 << 20).unwrap(),
        resources.clone(),
        scope.clone(),
        &|| true,
    )
    .unwrap();
    let (view, state) = prepare(&scope);
    let base = resources.snapshot();
    let result = fixture
        .runtime
        .runtime
        .block_on(command.execute_selected_view(view, None, keep_base));
    verify(&command, result, state);
    let released = resources.snapshot();
    // The callback can consume the prepared session as well as the replay.
    assert!(released.retained_bytes <= base.retained_bytes);
    assert_eq!(
        (released.native_fds, released.backing_bytes),
        (base.native_fds, base.backing_bytes),
    );
}

pub(in crate::runtime::dice) fn execute_selected_view(
    runtime: &WorkspaceRuntime,
    command: &RepositoryWorkspaceCommand,
    view: PreparedGuestNamespaceViewLease,
    replay: Option<&mut crate::runtime::repository_physical_root::SelectedProcessReplay>,
) -> Result<crate::runtime::repository_physical_root::SelectedProcessObservation, PhysicalRootError>
{
    runtime
        .runtime
        .block_on(command.execute_selected_view(view, replay, false))
}
