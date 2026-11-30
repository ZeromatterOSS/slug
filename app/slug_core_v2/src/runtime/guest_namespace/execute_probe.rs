use std::process::Command;

use super::*;
use crate::runtime::dice::source_service::SourceServiceLimits;
use crate::runtime::dice::source_service::SourceServiceScope;
use crate::runtime::repository_physical_root::PhysicalRootError;
use crate::runtime::repository_physical_root::RepositoryRootResourceLimits;
use crate::runtime::repository_physical_root::RepositoryRootResources;
use crate::runtime::repository_physical_root::RepositoryWorkspaceCommand;

// The fixture uses raw syscalls so an independently changing libc startup
// cannot mask which selected entry and descriptor permissions were exercised.
const PROBE: &str = r#"
.text
.global _start
_start:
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
    mov $37, %edi
    jmp finish
denied:
    mov $83, %eax
    mov 32(%rsp), %rdi
    mov $493, %esi
    syscall
    jmp failed
reexec:
    mov $59, %eax
    mov 8(%rsp), %rdi
    lea 8(%rsp), %rsi
    xor %edx, %edx
    syscall
failed:
    mov $99, %edi
finish:
    mov $60, %eax
    syscall
.section .note.GNU-stack,"",@progbits
"#;

#[test]
#[ignore = "requires the installed native helper, host GNU as/ld and a finite supervisor"]
fn installed_selected_payload_executes_the_sealed_generator_and_denies_unknown_operations() {
    let input = tempfile::tempdir().unwrap();
    let source = input.path().join("probe.S");
    let object = input.path().join("probe.o");
    let elf = input.path().join("generator");
    let asset = input.path().join("owned");
    let unowned = input.path().join("unowned");
    let contents = b"certified";
    fs::write(&asset, contents).unwrap();
    fs::write(&unowned, contents).unwrap();
    fs::write(&source, PROBE).unwrap();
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
    let sha = hex::encode(sha2::Sha256::digest(fs::read(&elf).unwrap()));
    let run = |path: &Path, kind: &str| {
        let fixture = Fixture::new(&format!(
            r#"
def impl(ctx):
    tool=ctx.path('bin/generator')
    ctx.download(url='file://{}',output=tool,sha256='{sha}',executable=True)
    ctx.execute([tool,'{}','{kind}', '/__slug_module/forbidden'])
ext=module_extension(implementation=impl)
"#,
            elf.display(),
            path.display()
        ));
        let policy = host_leaf_policy(&fixture, &[&asset], &[], &[]);
        let view = prepare(&fixture, &policy, guest(11));
        let workspace = fixture.key.workspace().clone();
        let resources = RepositoryRootResources::new(
            RepositoryRootResourceLimits::new(128 << 20, 256, 3 << 30).unwrap(),
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(24);
        let scope = SourceServiceScope::new_command(
            workspace.clone(),
            deadline,
            deadline + Duration::from_secs(3),
            SourceServiceLimits::default(),
            resources.clone(),
        )
        .unwrap();
        let command = RepositoryWorkspaceCommand::new(
            workspace,
            1,
            slug_bzlmod_v2::RepositoryWorkspaceRetentionLimits::new(1, 1 << 20, 1 << 20).unwrap(),
            resources.clone(),
            scope,
            &|| true,
        )
        .unwrap();
        let base = resources.snapshot();
        let result = fixture.runtime.runtime.block_on(async {
            let scratch = command
                .initialize_selected_scratch(
                    view.facts().profile().tool_sources().prefix().dupe(),
                    &|| true,
                )
                .await?;
            let runtime = command
                .install_selected_runtime(&scratch, view, &|| true)
                .await?;
            command
                .execute_selected_workspace(scratch, runtime, &|| true)
                .await
        });
        match (kind, result) {
            ("good", Ok(workspace)) => assert_eq!(
                workspace.output_for_test(),
                (37, contents.as_slice(), contents.as_slice())
            ),
            ("deny" | "again", Err(PhysicalRootError::Io(error))) => {
                assert_eq!(error.to_string(), "repository helper stage 21 errno 1")
            }
            ("unowned", Err(PhysicalRootError::Io(error))) => assert_eq!(
                error.to_string(),
                "selected runtime path lacks a certified read"
            ),
            (_, Err(error)) => panic!("selected execute {kind}: {error:?}"),
            _ => panic!("unexpected successful selected execute {kind}"),
        }
        let released = resources.snapshot();
        assert_eq!(
            (
                released.retained_bytes,
                released.native_fds,
                released.backing_bytes
            ),
            (base.retained_bytes, base.native_fds, base.backing_bytes),
        );
        fixture.restored();
    };
    run(&asset, "good");
    run(&asset, "deny");
    run(&asset, "again");
    run(&unowned, "unowned");
}
