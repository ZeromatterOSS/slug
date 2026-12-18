import json
import unittest

from tools.v2_oracle import bootstrap_crate_info as crate


class ObservableCrateInfoTests(unittest.TestCase):
    def test_shape_and_order(self):
        source = ["@@//:x", "", "x", True, False, False]
        other = ["@@//:y", "", "y", True, False, False]
        self.assertNotEqual(
            crate._field("srcs", ["depset", "postorder", [source, other]]),
            crate._field("srcs", ["depset", "postorder", [other, source]]),
        )
        self.assertNotEqual(
            crate._field("cfgs", ["strings", ["a", "a", "b"]]),
            crate._field("cfgs", ["strings", ["a", "b", "a"]]),
        )
        self.assertNotEqual(crate._field("metadata", ["none"]), crate._field("metadata", ["absent"]))
        for name, body in (
            ("cfgs", ["strings", ["feature=/tmp/x"]]),
            ("root_path", ["text", "path"]),
            ("owner", ["text", "@@//:x"]),
            ("root", ["file", ["@@//:x", "", "x", True, True, False]]),
            ("srcs", ["depset", "invalid", []]),
            ("deps", ["depset", "default", []]),
        ):
            with self.subTest(name=name, body=body), self.assertRaises(ValueError):
                crate._field(name, body)

    def test_report_cannot_credit_open_or_change_capture(self):
        selected = "@@//:a"
        configuration = "a" * 64
        fields = [[name, ["open", "unsupported_shape" if name in crate.COVERED else "unsupported_schema", None, None]]
                  for name in crate.FIELDS]
        fields[crate.FIELDS.index("name")][1] = ["text", "crate"]
        raw = (json.dumps([crate.SECTION, selected, crate.PROVIDER, True, fields]) + "\n").encode()
        base = {"production_edge_profile": "installed_bootstrap", "bazel_graph": "/tmp/graph.json",
                "bazel_graph_sha256": "b" * 64, "configuration_flags": ["--compilation_mode=opt"]}
        entry, _ = crate.fixture_sidecar(raw, [selected], configuration, base)
        fixture = dict(base, crate_info_observable=entry)
        pairing = {"production_edge_profile": "installed_bootstrap", "edges_equal": True,
                   "source_exec_paths": {"edges_equal": True}, "configuration_pairs": [[configuration, "slugcfg-v2:" + "c" * 64]]}
        counts = {name: {"matched": int(name == "name"), "different": 0, "open": int(name != "name")}
                  for name in crate.FIELDS}
        report = {"matched": False, "bazel_capture_sha256": entry["sha256"],
                  "bazel_graph_sha256": base["bazel_graph_sha256"], "configured_rows": 1,
                  "configuration_pair": pairing["configuration_pairs"][0], "fields": counts}
        def verify():
            return crate.verify_protected_report(crate.MARKER + json.dumps(report).encode() + b"\n",
                0, bazel_raw=raw, fixture=fixture, action_pairing=pairing)
        self.assertEqual(verify(), report)
        counts["root_path"] = {"matched": 1, "different": 0, "open": 0}
        with self.assertRaises(ValueError):
            verify()
        counts["root_path"] = {"matched": 0, "different": 0, "open": 1}
        report["bazel_capture_sha256"] = "d" * 64
        with self.assertRaises(ValueError):
            verify()


    def test_empty_literals_v2_keeps_old_scope_and_exact_shapes(self):
        schema = crate.empty_literal_schema()
        self.assertEqual(len(schema.formatter_bytes()), schema.FORMATTER_BYTES)
        self.assertEqual(len(crate.formatter_bytes()), crate.FORMATTER_BYTES)
        self.assertEqual(crate._field("aliases", ["pairs", []], empty_literals=True), ("pairs", ()))
        self.assertEqual(crate._field("root_path", ["text", ""], empty_literals=True), ("text", ""))
        for name in crate.EMPTY_DEPSETS:
            with self.subTest(name=name):
                with self.assertRaises(ValueError):
                    crate._field(name, ["empty_depset", "default"])
                self.assertEqual(crate._field(name, ["empty_depset", "postorder"], empty_literals=True),
                                 ("empty_depset", "postorder"))
        rows = [["FIRST", "a"], ["_SECOND", "b"]]
        self.assertNotEqual(crate._field("rustc_env", ["pairs", rows], empty_literals=True),
                            crate._field("rustc_env", ["pairs", rows[::-1]], empty_literals=True))
        for name, body in (
            ("aliases", ["pairs", rows]), ("root_path", ["text", "src/lib.rs"]),
            ("deps", ["depset", "default", []]), ("deps", ["empty_depset", "other"]),
            ("rustc_env", ["pairs", [["A", "x"], ["A", "y"]]]),
            ("rustc_env", ["pairs", [["A-B", "x"]]]),
            ("rustc_env", ["pairs", [["A", "a/b"]]]),
            ("rustc_env", ["pairs", [["A", ".."]]]),
        ):
            with self.subTest(name=name, body=body), self.assertRaises(ValueError):
                crate._field(name, body, empty_literals=True)

    def test_empty_literal_schema_rejects_v1_and_unproved_match(self):
        schema = crate.empty_literal_schema()
        selected = "@@//:a"
        configuration = "a" * 64
        fields = [[name, ["open", "unsupported_shape", None, None]] for name in crate.FIELDS]
        fields[crate.FIELDS.index("aliases")][1] = ["pairs", []]
        raw = (json.dumps([schema.SECTION, selected, crate.PROVIDER, True, fields]) + "\n").encode()
        with self.assertRaises(ValueError):
            crate.decode_capture(raw, [selected], configuration)
        base = {"production_edge_profile": "installed_bootstrap", "bazel_graph": "/tmp/graph.json",
                "bazel_graph_sha256": "b" * 64, "configuration_flags": ["--compilation_mode=opt"]}
        entry, _ = schema.fixture_sidecar(raw, [selected], configuration, base)
        fixture = dict(base, crate_info_observable=entry)
        pairing = {"production_edge_profile": "installed_bootstrap", "edges_equal": True,
                   "source_exec_paths": {"edges_equal": True},
                   "configuration_pairs": [[configuration, "slugcfg-v2:" + "c" * 64]]}
        counts = {name: {"matched": int(name == "aliases"), "different": 0, "open": int(name != "aliases")}
                  for name in crate.FIELDS}
        report = {"matched": False, "bazel_capture_sha256": entry["sha256"],
                  "bazel_graph_sha256": base["bazel_graph_sha256"], "configured_rows": 1,
                  "configuration_pair": pairing["configuration_pairs"][0], "fields": counts}
        def verify():
            return schema.verify_protected_report(crate.MARKER + json.dumps(report).encode() + b"\n",
                0, bazel_raw=raw, fixture=fixture, action_pairing=pairing)
        self.assertEqual(verify(), report)
        counts["deps"] = {"matched": 1, "different": 0, "open": 0}
        with self.assertRaises(ValueError):
            verify()
