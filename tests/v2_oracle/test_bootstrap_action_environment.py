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
        return environment.verify_report(self.raw, self.text, self.fixture, self.report,
                                         family_raw=getattr(self, "family_raw", None))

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

    def add_cpp(self):
        self.graph["targets"].append(dict(id=4, ruleClassId=1, label="//app:allocator"))
        self.graph.update(ruleClasses=[dict(id=1, name="cc_library")], artifacts=[], pathFragments=[])
        self.graph["actions"].append(dict(mnemonic="CargoBuildScriptRun", primaryOutputId=8))
        rows = [dict(family="CargoBuildScriptRun", primary_artifact=8)]
        for primary in (9, 10):
            self.graph["artifacts"].append(dict(id=primary, pathFragmentId=primary))
            self.graph["pathFragments"].append(dict(id=primary, label=f"out{primary}.o"))
            self.graph["actions"].append(dict(
                mnemonic="CppCompile", primaryOutputId=primary, outputIds=[primary],
                targetId=4, configurationId=1, discoversInputs=True, actionKey=f"{primary:064x}",
                executionPlatform="//host:platform", environmentVariables=[
                    dict(key="PATH", value="/bin"), dict(key="PWD", value="/proc/self/cwd")]))
            rows.append(dict(family="CppCompile", primary_artifact=primary, argv=["/usr/bin/gcc", "-c"],
                             rule_class="cc_library", action_key=f"{primary:064x}",
                             configuration_checksum="a"*64, discovers_inputs=True))
        self.commands = dict(scope="bazel_family_logical_argv", version=1, actions=rows,
                             roster=dict(CargoBuildScriptRun=1, CppCompile=2))
        self.command_report = dict(scope="paired_family_logical_argv", matched=True,
                                   cpp_first_open_detail=None, cpp_role_coverage=[2, 0, 2],
                                   families=dict(CppCompile=dict(roster=2, normalized=2, projection_equal=2,
                                                                matched=True, open=0, first_open=None)))
        self.cpp = dict(roster=2, maps=2, ordered=2, configured_gcc_path_only=2)
        self.report.update(family_command_argv=self.command_report, canonical_cpp_compile=self.cpp)
        for row in (self.report, self.release, self.trees, self.census, self.report["canonical_fixed_environment"]):
            row["paired_actions"] = 10
        self.bind_cpp()

    def bind_cpp(self):
        self.bind()
        graph_sha = self.fixture["bazel_graph_sha256"]
        self.commands["release_graph_sha256"] = graph_sha
        self.family_raw = json.dumps(self.commands).encode()
        digest = hashlib.sha256(self.family_raw).hexdigest()
        self.fixture.update(inspect_family_commands=True,
                            family_commands=dict(path="/private/bazel-family-commands.json", sha256=digest))
        self.command_report.update(release_graph_sha256=graph_sha, sidecar_sha256=digest)

    def test_cpp_verdicts_are_bound_to_the_full_matched_roster(self):
        self.add_cpp()
        self.assertEqual(self.verify(), 1)
        self.rejects(self.cpp, roster=1, ordered=1, maps=1, configured_gcc_path_only=1)
        self.rejects(self.command_report, matched=False, sidecar_sha256="0"*64, cpp_role_coverage=[2, 1, 2])
        self.rejects(self.command_report["families"]["CppCompile"], normalized=1, open=1, matched=False)
        self.rejects(self.fixture, inspect_family_commands=False)
        self.family_raw = None
        self.assertRaises(ValueError, self.verify)

    def test_cpp_receipt_cannot_cover_substituted_compiler_or_primary(self):
        self.add_cpp()
        last = self.commands["actions"][-1]
        for key, value in (("argv", ["/opt/gcc"]), ("primary_artifact", 9),
                           ("action_key", "a"*64), ("configuration_checksum", "b"*64)):
            with self.subTest(key=key):
                previous = last[key]
                last[key] = value
                self.bind_cpp()
                self.assertRaises(ValueError, self.verify)
                last[key] = previous

    def test_cpp_graph_order_is_independent_of_the_report(self):
        self.add_cpp()
        self.graph["actions"][-1]["environmentVariables"].reverse()
        self.bind_cpp()
        self.assertRaises(ValueError, self.verify)
