import hashlib
import json
import unittest

from tools.v2_oracle import bootstrap_action_files as files


def digest(data):
    return hashlib.sha256(data).hexdigest()


def write(output, body):
    fields = "" if body is None else f"  IsExecutable: false\n  FileWriteContents: [{body}]\n"
    return (f"action 'write'\n  Mnemonic: FileWrite\n  Target: @@//:write\n  Configuration: opt\n"
            f"  ActionKey: {'1' * 64}\n  Inputs: []\n  Outputs: [{output}]\n{fields}\n").encode()


class BootstrapActionFiles(unittest.TestCase):
    def setUp(self):
        root = dict(mnemonic="RepoMappingManifest", targetId=1, configurationId=1,
                    outputIds=[1], primaryOutputId=1, fileContents="a,b,é\n")
        link = dict(mnemonic="Symlink", outputIds=[7], primaryOutputId=7)
        self.graph = {
            "targets": [dict(id=1, label=files.OWNER[2:]), dict(id=2, label="//other:slug")],
            "configuration": [dict(id=1, checksum="a" * 64), dict(id=2, checksum="b" * 64, isTool=True)],
            "actions": [
                dict(root, targetId=2, primaryOutputId=2, outputIds=[2], fileContents="other"),
                dict(root, configurationId=2, primaryOutputId=3, outputIds=[3], fileContents="tool"),
                root, *[dict(mnemonic="FileWrite", primaryOutputId=i, outputIds=[i]) for i in (4, 5, 6)],
                link, link.copy(),
            ],
        }
        self.text = write("a", "") + write("b", "eA==") + write("c", None)
        self.report = dict(
            production_edge_profile="installed_bootstrap", paired_actions=7, edges_equal=True,
            source_exec_paths=dict(edges_equal=True),
            repo_mapping_manifest=dict(matched=True, owner=files.OWNER, mnemonic="RepoMappingManifest",
                                       paired_actions=7, executable=False, action_key_compared=False,
                                       bytes=6, sha256=digest(b"a,b,\xe9\n")),
            literal_file_write_fields=dict(matched=True, mnemonic="FileWrite", scope="scalar content",
                                           paired_actions=2, action_key_compared=False),
        )
        self.pin()

    def pin(self):
        self.raw = json.dumps(self.graph).encode()
        self.report["bazel_graph_sha256"] = digest(self.raw)
        self.fixture = dict(production_edge_profile="installed_bootstrap", bazel_graph="/slot/edges.json",
                            bazel_graph_sha256=digest(self.raw), configuration_flags=["--compilation_mode=opt"])
        entry = files.fixture_sidecar(self.raw, self.text, self.fixture)
        self.fixture.update(compare_repo_mapping_manifest=True, compare_file_write_fields=True,
                            bazel_file_write_text=entry)

    def verify(self):
        return files.verify_report(self.raw, self.text, self.fixture, self.report)

    def test_exact_root_latin1_and_empty_provider_distinct_from_absent(self):
        self.assertEqual(self.fixture["bazel_file_write_text"], dict(
            scope="installed_bootstrap_file_write_v1", path="/slot/bazel-file-writes.txt",
            sha256=digest(self.text), bazel_graph_sha256=digest(self.raw),
            configuration_flags=["--compilation_mode=opt"]))
        self.assertEqual(self.verify(), 2)
        self.graph["targets"][0]["label"] = files.OWNER
        self.pin()
        self.assertEqual(self.verify(), 2)

    def test_installed_file_write_census_includes_126_empty_providers(self):
        self.graph["actions"][3:6] = [
            dict(mnemonic="FileWrite", primaryOutputId=i, outputIds=[i]) for i in range(10, 140)]
        self.text = b"".join(write(i, "" if i < 136 else "eA==") for i in range(10, 140))
        self.report["paired_actions"] = self.report["repo_mapping_manifest"]["paired_actions"] = 134
        self.report["literal_file_write_fields"]["paired_actions"] = 130
        self.pin()
        self.assertEqual(self.verify(), 130)

    def test_bounds_and_duplicate_json_keys(self):
        for text in (b"", b"x" * (files.MAX_TEXT + 1)):
            with self.assertRaises(ValueError):
                files.fixture_sidecar(self.raw, text, self.fixture)
        for path in ("relative", "/slot/../edges", "/slot/bazel-file-writes.txt"):
            with self.assertRaises(ValueError):
                files.fixture_sidecar(self.raw, self.text, dict(self.fixture, bazel_graph=path))
        raw = b'{"targets": [],' + self.raw[1:]
        fixture = dict(self.fixture, bazel_graph_sha256=digest(raw))
        fixture["bazel_file_write_text"] = files.fixture_sidecar(raw, self.text, fixture)
        with self.assertRaises(ValueError):
            files.verify_report(raw, self.text, fixture, dict(self.report, bazel_graph_sha256=digest(raw)))

    def test_fixture_and_report_must_share_the_same_capture(self):
        for raw, text in ((self.raw + b" ", self.text), (self.raw, self.text + b"\n")):
            with self.assertRaises(ValueError):
                files.verify_report(raw, text, self.fixture, self.report)
        for row, changes in (
            (self.fixture, dict(production_edge_profile="other", configuration_flags=["--other"],
                                compare_file_write_fields=1, compare_repo_mapping_manifest=False)),
            (self.fixture["bazel_file_write_text"], dict(path="/other/writes", scope="stale", extra=True)),
            (self.report, dict(bazel_graph_sha256="0" * 64, paired_actions=8, edges_equal=False,
                               source_exec_paths={}, repo_mapping_manifest=None, literal_file_write_fields=None)),
            (self.report["repo_mapping_manifest"], dict(matched=1, executable=0, owner="//other:slug", bytes=7,
                                                       sha256=digest("a,b,é\n".encode()), paired_actions=1)),
            (self.report["literal_file_write_fields"], dict(matched=False, scope="nonempty scalar content",
                                                           paired_actions=1, action_key_compared=True)),
        ):
            original = row.copy()
            for field, bad in changes.items():
                with self.subTest(field=field), self.assertRaises(ValueError):
                    row[field] = bad
                    self.verify()
                row.clear()
                row.update(original)

    def test_reject_ambiguous_or_unconfigured_manifest_and_conflicting_symlink(self):
        root = self.graph["actions"][2]
        for changes in (dict(configurationId=2), dict(targetId=2), dict(fileContents=""),
                        dict(isExecutable=True), dict(fileContents="€"), dict(configurationId=True)):
            self.graph["actions"][2] = dict(root, **changes)
            self.pin()
            with self.assertRaises(ValueError):
                self.verify()
        self.graph["actions"][2] = root
        for extra in (dict(root, primaryOutputId=8, outputIds=[8]), dict(self.graph["actions"][-1], targetId=2)):
            self.graph["actions"].append(extra)
            self.pin()
            with self.assertRaises(ValueError):
                self.verify()
            self.graph["actions"].pop()

    def test_reject_incomplete_or_duplicate_text_witness(self):
        for text in (write("a", ""), self.text.replace(b"  FileWriteContents: []\n", b""),
                     self.text.replace(b"  FileWriteContents: []", b"  FileWriteContents: []\n  FileWriteContents: []")):
            self.text = text
            self.pin()
            with self.assertRaises(ValueError):
                self.verify()
