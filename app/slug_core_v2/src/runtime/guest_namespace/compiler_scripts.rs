//! rules_cc 0.2.17 unix_cc_configure.bzl:237–253, 430–471, Linux GCC.
//! Source pins are from rules_cc+, outputs from Bazel 9.2 local_config_cc.
use sha2::Digest;
use sha2::Sha256;
use slug_bzlmod_v2::RepositorySourceSnapshotKind;
use slug_bzlmod_v2::RepositorySourceSnapshotNode as Node;
use slug_bzlmod_v2::RepositorySourceSnapshotState;
use slug_bzlmod_v2::RepositoryWorkspaceBody;
use slug_bzlmod_v2::RepositoryWorkspaceOperation as Operation;

use super::*;

struct Pin(usize, &'static str);

impl Pin {
    fn body(&self, body: &RepositoryWorkspaceBody) -> bool {
        if body.len() != self.0 {
            return false;
        }
        let mut hash = Sha256::new();
        body.for_each_chunk(&mut |chunk| hash.update(chunk));
        hex::encode(hash.finalize()) == self.1
    }
}

struct Script {
    source: &'static str,
    input: Pin,
    destination: &'static str,
    output: Pin,
    substitutions: &'static [(&'static str, &'static str)],
}

static SCRIPTS: [Script; 3] = [
    Script {
        source: "cc/private/toolchain/validate_static_library.sh.tpl",
        input: Pin(
            1881,
            "dac4472af5a1367ecd8a3c27a71fbbf308c03af97312973eca07cb3577bb6b97",
        ),
        destination: "validate_static_library.sh",
        output: Pin(
            1877,
            "808d17e44d12a4e433a3f2d810760b641afce3714e44d350ba53ea7cf773dce8",
        ),
        substitutions: &[
            ("%{c++filt}", "/usr/bin/c++filt"),
            ("%{nm_extra_args}", ""),
            ("%{nm}", "/usr/bin/nm"),
        ],
    },
    Script {
        source: "cc/private/toolchain/linux_cc_wrapper.sh.tpl",
        input: Pin(
            1398,
            "91ab819c39ce1441d2d480cb39c176dcf78304a5f361eb934d923e42eb9a2205",
        ),
        destination: "cc_wrapper.sh",
        output: Pin(
            1399,
            "44de34ffa88565ff276fc5aa9971b262291db42cb486eb11cfece50454176d9b",
        ),
        substitutions: &[("%{cc}", "/usr/bin/gcc"), ("%{env}", "")],
    },
    Script {
        source: "cc/private/toolchain/gcc_deps_scanner_wrapper.sh.tpl",
        input: Pin(
            237,
            "91ed82d076a9d9f0c24f58887a2f3426aab0044b529d678f591a27a9d35865cd",
        ),
        destination: "deps_scanner_wrapper.sh",
        output: Pin(
            238,
            "d273dd7612f1b110942c32c7e74046f27926fd576395d7fce0f225784fd21a1b",
        ),
        // Although unused in GCC's template, the scanner entry is authored.
        substitutions: &[
            ("%{cc}", "/usr/bin/gcc"),
            ("%{deps_scanner}", "cpp-module-deps-scanner_not_found"),
            ("%{env}", ""),
        ],
    },
];

fn script(index: usize) -> Option<&'static Script> {
    SCRIPTS.get(index.checked_sub(5)?)
}

pub(super) fn path(index: usize) -> &'static str {
    script(index)
        .expect("checked compiler template index")
        .source
}

pub(super) fn pinned(index: usize, node: &Node) -> bool {
    let (Some(row), Node::File(digest)) = (script(index), node) else {
        return false;
    };
    digest.size_bytes() == row.input.0 as u64 && hex::encode(digest.sha256()) == row.input.1
}

pub(super) fn source_bytes(index: usize, bytes: &[u8]) -> bool {
    script(index).is_some_and(|row| {
        bytes.len() == row.input.0 && hex::encode(Sha256::digest(bytes)) == row.input.1
    })
}

pub(super) fn matches(
    index: usize,
    operation: &Operation,
    source: &RepositorySourceSnapshotState,
) -> bool {
    let Some(row) = script(index) else {
        return false;
    };
    let slot = source.reservation();
    let request = slot.request();
    let module = Some(("rules_cc", "0.2.17"));
    request.repository().as_str() == "rules_cc+"
        && request.kind() == RepositorySourceSnapshotKind::Immutable
        && request.selected_identity() == module
        && request.module_metadata() == module
        && source
            .entry(row.source)
            .is_some_and(|entry| pinned(index, entry.node()))
        && row.matches(
            operation,
            slot.display_root(),
            PathObservationNamespace::Materialization(slot.instance()),
        )
}

impl Script {
    fn matches(
        &self,
        operation: &Operation,
        root: &NormalizedAbsolutePath,
        namespace: PathObservationNamespace,
    ) -> bool {
        let Operation::Template {
            path,
            body,
            mode: 0o755,
            source,
            source_body,
            substitutions,
        } = operation
        else {
            return false;
        };
        path.as_str() == self.destination
            && source.namespace() == namespace
            && source.path().as_path().as_os_str() == root.as_path().join(self.source).as_os_str()
            && substitutions
                .iter()
                .map(|(key, value)| (key.as_str(), value.as_str()))
                .eq(self.substitutions.iter().copied())
            && self.input.body(source_body)
            && self.output.body(body)
    }
}

#[test]
fn locked_compiler_templates_pin_three_regular_sources_in_operation_order() {
    use slug_workspace_v2::FileContentDigest;

    let node = |pin: &Pin| {
        let sha = hex::decode(pin.1).unwrap().try_into().unwrap();
        Node::File(FileContentDigest::new(sha, pin.0 as u64).unwrap())
    };
    for (index, name) in [
        (5, "validate_static_library.sh.tpl"),
        (6, "linux_cc_wrapper.sh.tpl"),
        (7, "gcc_deps_scanner_wrapper.sh.tpl"),
    ] {
        assert_eq!(path(index), format!("cc/private/toolchain/{name}"));
        let row = script(index).unwrap();
        let file = node(&row.input);
        assert!(pinned(index, &file));
        assert!(!pinned(index, &node(&row.output)));
        assert!(!pinned(index, &Node::Link(name.into())));
        assert!(!source_bytes(index, &vec![0; row.input.0]));
        for other in [4, 5, 6, 7, 8, usize::MAX] {
            assert_eq!(pinned(other, &file), other == index);
        }
    }
}

#[test]
fn locked_compiler_templates_bind_snapshot_mode_order_and_unused_scanner() {
    use slug_bzlmod_v2::HostRepositoryLabelPathValue;
    use slug_workspace_v2::PathObservationInstanceId;

    // Tiny input and output exercise the body checks without copying a script.
    let row = Script {
        input: Pin(
            5,
            "0df91eeff345c31a25dd9aeadf7063b615076eb76c8fa408ef1638e76e2d0f44",
        ),
        output: Pin(
            12,
            "321fe5786ee411f6b734ff93f793a8119dd215bd398cc02a1d680f3610e2de39",
        ),
        ..SCRIPTS[2]
    };
    let root = NormalizedAbsolutePath::new("/snapshot").unwrap();
    let ns = |id| PathObservationNamespace::Materialization(PathObservationInstanceId::new(id));
    let offer = |id, name: &str, args: &[(&str, &str)]| Operation::Template {
        path: "deps_scanner_wrapper.sh".into(),
        mode: 0o755,
        source: HostRepositoryLabelPathValue::new(
            NormalizedAbsolutePath::new(root.as_path().join(name)).unwrap(),
            ns(id),
        )
        .unwrap(),
        source_body: b"%{cc}".to_vec().into(),
        body: b"/usr/bin/gcc".to_vec().into(),
        substitutions: args
            .iter()
            .map(|&(k, v)| (compact_str::CompactString::new(k), v.into()))
            .collect(),
    };
    let args = [
        ("%{cc}", "/usr/bin/gcc"),
        ("%{deps_scanner}", "cpp-module-deps-scanner_not_found"),
        ("%{env}", ""),
    ];
    let accepts = |op: &Operation| row.matches(op, &root, ns(7));
    let valid = offer(7, path(7), &args);
    assert!(accepts(&valid));
    assert!(!accepts(&offer(8, path(7), &args)));
    assert!(!accepts(&offer(
        7,
        "other/gcc_deps_scanner_wrapper.sh.tpl",
        &args
    )));
    assert!(!accepts(&offer(7, path(7), &[args[0], args[2]])));
    assert!(!accepts(&offer(7, path(7), &[args[1], args[0], args[2]])));
    for field in 0..5 {
        let mut changed = valid.clone();
        let Operation::Template {
            path,
            body,
            source_body,
            mode,
            substitutions,
            ..
        } = &mut changed
        else {
            unreachable!()
        };
        match field {
            0 => *mode = 0o644,
            1 => *path = "cc_wrapper.sh".into(),
            2 => *source_body = b"%{CC}".to_vec().into(),
            3 => *body = b"/usr/bin/g++".to_vec().into(),
            _ => {
                substitutions.insert("%{deps_scanner}".into(), "clang-scan-deps".into());
            }
        }
        assert!(!accepts(&changed));
    }
}
