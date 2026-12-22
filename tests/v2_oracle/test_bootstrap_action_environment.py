import copy
import hashlib
import json
import unittest

from tools.v2_oracle import bootstrap_action_environment as environment


class InstalledEnvironmentTest(unittest.TestCase):
    def setUp(self):
        self.text = b"SourceSymlinkManifest\n\nRepoMappingManifest\n\nSymlinkTree\n\n"
        self.graph = dict(
            targets=[dict(id=i, label=owner) for i, owner in enumerate(environment.BINARY_OWNERS, 1)],
            configuration=[dict(id=1, checksum="a"*64), dict(id=2, checksum="b"*64)],
            actions=[dict(mnemonic="Rustc", targetId=i, configurationId=cfg,
                          primaryOutputId=i, outputIds=[i]) for i, cfg in enumerate((1, 2, 1), 1)]
                    + [dict(mnemonic=name, primaryOutputId=i, outputIds=[i])
                       for i, name in enumerate(environment.FAMILIES, 4)])
        link = dict(mnemonic="Symlink", primaryOutputId=7, outputIds=[7])
        self.graph["actions"].extend([link, link.copy()])
        self.release = dict(scope="paired_release_rustc_fixed_environment_v2", paired_actions=7,
                            raw_unresolved=1, release_capture=True, release_refusal=None, release_roles=4,
                            release_coordinate=[0, 5], producer_slots=[[1, 0, 4, 0], [2, 0, 3, 0]],
                            changed_generated=2, normalized=True, ordered=True, matched=True)
        self.trees = dict(scope="pinned_bazel_9_2_runfiles_support_constructor_v1", paired_actions=7,
                          raw_unproved=1, candidates=1, proved=1, first_open=None, matched=True,
                          action_key_fingerprint_open=1, work=[100, 262144])
        self.census = dict(scope="paired_fixed_environment_residual_v1", paired_actions=7,
                           tree_fixed_observed=[1, 0], text=dict(status="captured", text_rows=3,
                           raw_rows=3, joined=3, ambiguous=0, unavailable=0))
        self.report = dict(production_edge_profile="installed_bootstrap", edges_equal=True, paired_actions=7,
                           source_exec_paths=dict(edges_equal=True), owner_execution_platforms=dict(matched=True),
                           canonical_fixed_environment=dict(scope="canonical_fixed_environment_map",
                                                            paired_actions=7, key_differences=0, refused=0),
                           canonical_native_environment_census=self.census,
                           canonical_native_symlink_tree_constructor_class=self.trees,
                           canonical_release_rustc_fixed_environment_roles=self.release)
        self.bind()

    def bind(self):
        self.raw = json.dumps(self.graph).encode()
        digest = hashlib.sha256(self.raw).hexdigest()
        self.fixture = dict(production_edge_profile="installed_bootstrap", configuration_flags=["-c", "opt"],
                            compare_fixed_environment_map=True, bazel_graph="/private/graph", bazel_graph_sha256=digest)
        entry = environment.fixture_sidecar(self.raw, self.text, self.fixture)
        self.fixture["bazel_native_environment_text"] = entry
        self.report.update(bazel_graph_sha256=digest, bazel_native_environment_text_sha256=entry["sha256"])

    def verify(self):
        return environment.verify_report(self.raw, self.text, self.fixture, self.report)

    def rejects(self, row, **changes):
        for key, value in changes.items():
            with self.subTest(key=key), self.assertRaises(ValueError):
                before = row[key]
                try:
                    row[key] = value
                    self.verify()
                finally:
                    row[key] = before

    def test_complete_proofs_fold_identical_shared_source_symlinks(self):
        self.assertEqual(self.verify(), 1)

    def test_capture_custody_and_separate_operation(self):
        self.rejects(self.report, bazel_graph_sha256="0"*64, bazel_native_environment_text_sha256="0"*64)
        self.rejects(self.fixture, configuration_flags=["-c", "dbg"], compare_fixed_environment_map=False)
        self.fixture["rustc_family_windows"] = []
        self.assertRaises(ValueError, self.verify)

    def test_partial_or_absent_optional_verdicts(self):
        self.rejects(self.report, canonical_release_rustc_fixed_environment_roles=None,
                     canonical_native_symlink_tree_constructor_class=None, edges_equal=False)
        self.rejects(self.release, raw_unresolved=True, ordered=False, normalized=False, matched=False,
                     changed_generated=1, release_refusal="missing", release_roles=3, release_capture=1)
        self.rejects(self.trees, matched=False, first_open=0, candidates=0, proved=True,
                     action_key_fingerprint_open=0, raw_unproved=2, work=[262145, 262144])
        self.rejects(self.census, tree_fixed_observed=[True, 0])
        self.rejects(self.census["text"], joined=2, ambiguous=1)

    def test_coordinates_are_distinct_typed_and_owner_bound(self):
        first, second = self.release["producer_slots"]
        for slots in ([second, first], [first], [[True, 0, 4, 0], second], [[1, 1, 4, 0], second],
                      [[1, 0, 3, 0], second], [[1, 0, 7, 0], second]):
            self.rejects(self.release, producer_slots=slots)

    def test_graph_must_independently_establish_configurations_and_primaries(self):
        original = copy.deepcopy(self.graph)
        for index, changes in ((1, dict(configurationId=1)), (2, dict(configurationId=2)),
                               (1, dict(outputIds=[2, 9])), (0, dict(outputIds=[True])),
                               (0, dict(targetId=3)), (7, dict(mnemonic="Rustc"))):
            with self.subTest(index=index, changes=changes), self.assertRaises(ValueError):
                self.graph = copy.deepcopy(original)
                self.graph["actions"][index].update(changes)
                self.bind()
                self.verify()
