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

    def test_formatter_pin(self):
        self.assertEqual(len(cc.formatter_bytes()),cc.FORMATTER_BYTES)


if __name__=="__main__":
    unittest.main()
