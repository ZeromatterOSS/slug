import json
import unittest

from tools.v2_oracle import bootstrap_cc_info as cc


class CcInfoObservableTests(unittest.TestCase):
    def test_field_shape_and_open_authority(self):
        file=["@@//:a","","a",True,False,False]
        library=[[file,None,None,None,None,None],[[],[],[],[]],[False,False,False,False]]
        linker=["@@//:a",[library],["-pthread","-lstdc++"],[]]
        self.assertEqual(cc._field("Linkers",["linkers",[linker]]),1)
        self.assertEqual(list(cc.field_file_coordinates(["linkers",[linker]])), [tuple(file)])
        with self.assertRaises(ValueError):
            cc._field("Linkers",["linkers",[["@@//:a",[library],["-Lfoo"],[]]]])
        with self.assertRaises(ValueError):
            cc._field("Open",["one",None])
        library[0][0]=["@@//:a","","a",True,False,True]
        with self.assertRaises(ValueError):
            cc._field("Linkers",["linkers",[linker]])

    def test_report_cannot_promote_unobserved_fields(self):
        label="@@//:a"
        config="a"*64
        fields=[[name,["open"]] for name,_ in cc.FIELDS]
        wire=(json.dumps([cc.SECTION,label,cc.PROVIDER,True,fields])+"\n").encode("ascii")
        fixture={"production_edge_profile":"installed_bootstrap","bazel_graph":"/tmp/graph.json",
                 "bazel_graph_sha256":"b"*64,"configuration_flags":["--config=release"]}
        entry,_=cc.fixture_sidecar(wire,[label],config,fixture)
        fixture["cc_info_observable"]=entry
        pairing={"production_edge_profile":"installed_bootstrap","edges_equal":True,
                 "bazel_graph_sha256":"b"*64,"source_exec_paths":{"edges_equal":True},
                 "configuration_pairs":[[config,"slugcfg-v2:"+"c"*64]]}
        report={"matched":False,"bazel_capture_sha256":entry["sha256"],"bazel_graph_sha256":"b"*64,
                "configured_rows":1,"configuration_pair":pairing["configuration_pairs"][0],
                "fields":[[name,0,0,1] for name,_ in cc.FIELDS]}
        def check():
            stdout = cc.PAIRING_MARKER + json.dumps(pairing).encode() + b"\n"
            stdout += cc.MARKER + json.dumps(report).encode() + b"\n"
            return cc.verify_protected_report(stdout,0,bazel_raw=wire,fixture=fixture,action_pairing=pairing)
        self.assertFalse(check()["matched"])
        report["fields"][0]=[cc.FIELDS[0][0],1,0,0]
        with self.assertRaises(ValueError):
            check()

    def test_optional_merge_order_requires_exact_stock_shape_and_owner(self):
        import hashlib
        schema = cc.merge_order_schema()
        self.assertEqual(hashlib.sha256(schema.formatter_bytes()).hexdigest(), cc.MERGE_ORDER_FORMATTER_SHA256)
        self.assertEqual(hashlib.sha256(cc.formatter_bytes()).hexdigest(), cc.FORMATTER_SHA256)
        fields = [[name, ["order", "topological"] if name == cc.MERGE_ORDER_FIELD else ["open"]]
                  for name, _ in cc.FIELDS]
        def capture(owner, fields):
            return (json.dumps([schema.SECTION, owner, cc.PROVIDER, True, fields]) + "\n").encode()
        raw = capture(cc.MERGE_ORDER_OWNER, fields)
        _, rows = schema.decode_capture(raw, [cc.MERGE_ORDER_OWNER], "a"*64)
        self.assertEqual(rows[cc.MERGE_ORDER_OWNER][1][cc.MERGE_ORDER_FIELD], ["order", "topological"])
        with self.assertRaises(ValueError):
            cc.decode_capture(raw, [cc.MERGE_ORDER_OWNER], "a"*64)
        with self.assertRaises(ValueError):
            schema.decode_capture(capture("@@//:foreign", fields), ["@@//:foreign"], "a"*64)
        for body in (["order", "default"], ["order", "postorder"], ["order", "preorder"]):
            altered = [[name, body if name == cc.MERGE_ORDER_FIELD else value] for name, value in fields]
            with self.assertRaises(ValueError):
                schema.decode_capture(capture(cc.MERGE_ORDER_OWNER, altered), [cc.MERGE_ORDER_OWNER], "a"*64)

    def test_optional_empty_fields_require_exact_shape_and_preserve_v2(self):
        self._check_private_library_rows_require_core_order_and_exact_states()
        import hashlib
        schema = cc.empty_field_schema()
        self.assertEqual(hashlib.sha256(schema.formatter_bytes()).hexdigest(), schema.FORMATTER_SHA256)
        self.assertEqual(hashlib.sha256(cc.merge_order_schema().formatter_bytes()).hexdigest(), cc.MERGE_ORDER_FORMATTER_SHA256)
        for name in cc.EMPTY_SETS:
            with self.subTest(name=name):
                mode = cc._mode(name, "Open", True)
                self.assertEqual(cc._field(mode, ["empty_set", "postorder"]), 0)
                for wrong in (["empty_set", "bad"], ["empty_set", "default", []], ["none"]):
                    with self.assertRaises(ValueError):
                        cc._field(mode, wrong)
                with self.assertRaises(ValueError):
                    cc._field(cc._mode(name, "Open", False), ["empty_set", "default"])
        self.assertEqual(cc._field("NoneOnly", ["none"]), 0)
        self.assertEqual(cc._field("EmptyExtras", ["empty_extras"]), 0)
        for mode, body in (("NoneOnly", ["empty_extras"]), ("EmptyExtras", ["empty_extras", []]),
                           (cc._mode("compilation_context._header_info.deps", "Open", True), ["empty_set", "default"])):
            with self.assertRaises(ValueError):
                cc._field(mode, body)
        label = cc.MERGE_ORDER_OWNER
        fields = [[name, ["empty_set", "default"] if name in cc.EMPTY_SETS else ["open"]]
                  for name, _ in cc.FIELDS]
        raw = (json.dumps([schema.SECTION, label, cc.PROVIDER, True, fields]) + "\n").encode()
        _, rows = schema.decode_capture(raw, [label], "a" * 64)
        self.assertEqual(rows[label][1]["dep_info.transitive_noncrates.private_library_payload"],
                         ["empty_set", "default"])
        with self.assertRaises(ValueError):
            cc.merge_order_schema().decode_capture(raw, [label], "a" * 64)

    def _check_private_library_rows_require_core_order_and_exact_states(self):
        import hashlib
        schema = cc.private_library_schema()
        self.assertEqual(hashlib.sha256(schema.formatter_bytes()).hexdigest(), schema.FORMATTER_SHA256)
        label = cc.MERGE_ORDER_OWNER
        name = cc.PRIVATE_LIBRARY_NAMES[1]
        core = name.replace("private_library_payload", "core")
        library = [[["@@//:lib.pic.a", "", "lib.pic.a", True, False, False], None, None, None, None, None], [[], [], [], []], [False] * 4]
        def capture(private):
            fields = [[field, ["libraries", [library]] if field == core else private if field == name else ["open"]] for field, _ in cc.FIELDS]
            return (json.dumps([schema.SECTION, label, cc.PROVIDER, True, fields]) + "\n").encode()
        raw = capture(["private_libraries", [[0, 0, 0, 1, 0, 1]]])
        _, rows = schema.decode_capture(raw, [label], "a" * 64)
        self.assertTrue(cc._private_nominal_open(rows[label][1][name]))
        self.assertFalse(cc._private_nominal_open(["private_libraries", [[0,0,0,0,0,1]]]))
        self.assertEqual(len(list(schema.file_coordinates(rows))), 1)
        config = "a" * 64
        fixture = {"production_edge_profile":"installed_bootstrap", "bazel_graph":"/tmp/graph.json",
                   "bazel_graph_sha256":"b" * 64, "configuration_flags":["--config=release"]}
        pairing = {"production_edge_profile":"installed_bootstrap", "edges_equal":True,
                   "bazel_graph_sha256":"b"*64,"source_exec_paths":{"edges_equal":True},
                   "configuration_pairs":[[config,"slugcfg-v2:"+"c"*64]]}
        def report_for(raw):
            base = dict(fixture)
            entry, _ = schema.fixture_sidecar(raw,[label],config,base)
            base["cc_info_observable"] = entry
            report = {"matched":False,"bazel_capture_sha256":entry["sha256"],"bazel_graph_sha256":"b"*64,
                       "configured_rows":1,"configuration_pair":pairing["configuration_pairs"][0],
                       "fields":[[field,1,0,0] if field==core else [field,0,0,1] for field,_ in cc.FIELDS],
                       "private_library_bodies":[[0,0,1],[1,0,0],[0,0,1]]}
            def check():
                stdout=cc.PAIRING_MARKER+json.dumps(pairing).encode()+b"\n"+cc.MARKER+json.dumps(report).encode()+b"\n"
                return schema.verify_protected_report(stdout,0,bazel_raw=raw,fixture=base,action_pairing=pairing)
            return report,check
        report, check = report_for(raw)
        self.assertEqual(check(), report)
        private_field = next(row for row in report["fields"] if row[0] == name)
        private_field[1:] = [1,0,0]
        with self.assertRaises(ValueError): check()
        raw_none = capture(["private_libraries", [[0, 0, 0, 0, 0, 1]]])
        report, check = report_for(raw_none)
        next(row for row in report["fields"] if row[0] == name)[1:] = [1,0,0]
        self.assertEqual(check(), report)
        next(row for row in report["fields"] if row[0] == core)[1:] = [0,0,1]
        with self.assertRaises(ValueError): check()
        for invalid in (["private_libraries", [[1, 0, 0, 1, 0, 1]]], ["private_libraries", [[0, 3, 0, 1, 0, 1]]],
                        ["private_libraries", [[0, 0, True, 1, 0, 1]]], ["private_libraries", []]):
            with self.assertRaises(ValueError):
                schema.decode_capture(capture(invalid), [label], "a" * 64)
        with self.assertRaises(ValueError):
            cc.empty_field_schema().decode_capture(raw, [label], "a" * 64)

    def test_formatter_pin(self):
        self.assertEqual(len(cc.formatter_bytes()),cc.FORMATTER_BYTES)


if __name__=="__main__":
    unittest.main()
