use super::*;
use crate::command::digest_to_proto;

const ROOT: &str = "cfg/bin/subject.runfiles";

fn fixture() -> (proto::Tree, BTreeMap<String, ExpectedRunfilesNode>) {
    use ExpectedRunfilesNode::*;

    let child = proto::Directory {
        files: vec![proto::FileNode {
            name: "empty".into(),
            digest: Some(digest_to_proto(&ReapiDigest::of_bytes(b""))),
            ..Default::default()
        }],
        symlinks: vec![proto::SymlinkNode {
            name: "link".into(),
            target: "../../missing".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let root = proto::Directory {
        directories: ["a", "b"]
            .map(|name| proto::DirectoryNode {
                name: name.into(),
                digest: Some(digest_to_proto(&ReapiDigest::of_bytes(
                    &child.encode_to_vec(),
                ))),
            })
            .into(),
        symlinks: vec![proto::SymlinkNode {
            name: "MANIFEST".into(),
            target: "../subject.runfiles_manifest".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    (
        proto::Tree {
            root: Some(root.clone()),
            children: vec![child.clone(), child, root],
        },
        [
            ("MANIFEST", Symlink("../subject.runfiles_manifest".into())),
            ("a", Directory),
            ("a/empty", EmptyFile),
            ("a/link", Symlink("../../missing".into())),
            ("b", Directory),
            ("b/empty", EmptyFile),
            ("b/link", Symlink("../../missing".into())),
        ]
        .map(|(path, node)| (path.to_owned(), node))
        .into(),
    )
}

fn output(bytes: &[u8]) -> proto::OutputDirectory {
    proto::OutputDirectory {
        path: ROOT.into(),
        tree_digest: Some(digest_to_proto(&ReapiDigest::of_bytes(bytes))),
        ..Default::default()
    }
}

fn check(
    tree: &proto::Tree,
    expected: &BTreeMap<String, ExpectedRunfilesNode>,
) -> Result<VerifiedRunfilesTree, RemoteExecutionError> {
    let bytes = tree.encode_to_vec();
    verify_native_runfiles_tree(&output(&bytes), &bytes, ROOT, expected)
}

#[test]
fn native_runfiles_tree_accepts_exact_repeated_bodies_and_dangling_relative_links() {
    let (mut tree, expected) = fixture();
    let receipt = check(&tree, &expected).unwrap();
    assert_eq!(
        receipt.tree_digest,
        ReapiDigest::of_bytes(&tree.encode_to_vec())
    );
    assert_eq!(
        receipt.root_digest,
        ReapiDigest::of_bytes(&tree.root.as_ref().unwrap().encode_to_vec())
    );
    tree.children.truncate(1);
    let unique = check(&tree, &expected).unwrap();
    assert_eq!(receipt.root_digest, unique.root_digest);
    assert_ne!(receipt.tree_digest, unique.tree_digest);

    let bytes = tree.encode_to_vec();
    let error = decode_tree(
        &output(&bytes),
        &unique.tree_digest,
        &bytes,
        &mut Budget::default(),
    )
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("symlinks and node properties are unsupported")
    );
}

#[test]
fn native_runfiles_tree_refuses_missing_extra_and_incompatible_entries() {
    let (tree, expected) = fixture();
    for (path, node) in [
        ("a", ExpectedRunfilesNode::EmptyFile),
        ("a/empty", ExpectedRunfilesNode::Directory),
        (
            "a/link",
            ExpectedRunfilesNode::Symlink("../../other".into()),
        ),
        ("missing", ExpectedRunfilesNode::Directory),
    ] {
        let mut expected = expected.clone();
        expected.insert(path.into(), node);
        assert!(check(&tree, &expected).is_err());
    }
    let mut omit = expected.clone();
    omit.remove("a");
    assert!(check(&tree, &omit).is_err());

    for (digest, executable) in [(b"data".as_slice(), false), (b"", true)] {
        let mut wrong = tree.clone();
        let mut child = wrong.children[0].clone();
        child.files[0].digest = Some(digest_to_proto(&ReapiDigest::of_bytes(digest)));
        child.files[0].is_executable = executable;
        for directory in &mut wrong.root.as_mut().unwrap().directories {
            directory.digest = Some(digest_to_proto(&ReapiDigest::of_bytes(
                &child.encode_to_vec(),
            )));
        }
        wrong.children = vec![child];
        assert!(check(&wrong, &expected).is_err());
    }
    let mut wrong = tree;
    wrong.children.clear();
    assert!(check(&wrong, &expected).is_err());
}

#[test]
fn native_runfiles_tree_refuses_escape_overlaps_and_link_traversal_even_if_expected() {
    let (mut tree, mut expected) = fixture();
    tree.children.truncate(1);
    for target in [
        "/absolute",
        "../../../../escape",
        "../../../..",
        "../../../__slug_native_support__/recipe",
        "../subject.runfiles/a/empty",
        "../",
        ".",
        "..",
        "../..",
        "../../..",
        "a/../b",
        "a/link",
        "a/empty/child",
        "a/missing",
    ] {
        tree.root.as_mut().unwrap().symlinks[0].target = target.into();
        expected.insert(
            "MANIFEST".into(),
            ExpectedRunfilesNode::Symlink(target.into()),
        );
        assert!(check(&tree, &expected).is_err(), "accepted {target}");
        assert!(validate_worker_target(ROOT, "MANIFEST", target).is_err());
    }
    for target in [
        "../subject.runfiles_manifest",
        "../../other",
        "../../../source",
    ] {
        tree.root.as_mut().unwrap().symlinks[0].target = target.into();
        expected.insert(
            "MANIFEST".into(),
            ExpectedRunfilesNode::Symlink(target.into()),
        );
        check(&tree, &expected).unwrap();
        validate_worker_target(ROOT, "MANIFEST", target).unwrap();
    }
    tree.root.as_mut().unwrap().symlinks[0].name = "a".into();
    assert!(
        check(&tree, &expected)
            .unwrap_err()
            .to_string()
            .contains("duplicate")
    );
}

#[test]
fn native_runfiles_tree_refuses_foreign_wire_data_and_honors_shared_limits() {
    let (mut tree, expected) = fixture();
    let bytes = tree.encode_to_vec();
    let mut output_proto = output(&bytes);
    assert!(verify_native_runfiles_tree(&output_proto, &bytes, "other", &expected).is_err());
    output_proto.root_directory_digest = Some(digest_to_proto(&ReapiDigest::of_bytes(b"wrong")));
    assert!(verify_native_runfiles_tree(&output_proto, &bytes, ROOT, &expected).is_err());
    let mut duplicate = bytes.clone();
    duplicate.extend_from_slice(&[0x0a, 0]);
    assert!(
        verify_native_runfiles_tree(&output(&duplicate), &duplicate, ROOT, &expected)
            .unwrap_err()
            .to_string()
            .contains("duplicate singular field")
    );
    for mut bounded in [
        Budget {
            wire: bytes.len() as u64 - 1,
            ..Default::default()
        },
        Budget {
            entries: expected.len(),
            ..Default::default()
        },
        Budget {
            records: 2,
            ..Default::default()
        },
        Budget {
            paths: ROOT.len() + 1,
            ..Default::default()
        },
        Budget {
            depth: 1,
            ..Default::default()
        },
    ] {
        assert!(verify(&output(&bytes), &bytes, ROOT, &expected, &mut bounded).is_err());
    }
    tree.root.as_mut().unwrap().symlinks[0].node_properties = Some(Default::default());
    assert!(
        check(&tree, &expected)
            .unwrap_err()
            .to_string()
            .contains("unsupported")
    );
}
#[test]
fn native_runfiles_tree_bounds_relative_as_well_as_resolved_depth() {
    let root = format!("root{}", "/x".repeat(128));
    let boundary = format!("{}outside{}", "../".repeat(129), "/y".repeat(126));
    assert!(validate_worker_target(&root, "link", &boundary).is_ok());
    assert!(validate_worker_target(&root, "link", &format!("{boundary}/y")).is_err());
}
