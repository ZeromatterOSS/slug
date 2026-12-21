import copy
import hashlib
import json
import unittest

from tools.v2_oracle.bootstrap_dep_info import (
    FIELDS, FORMATTER_SHA256, MARKER, MAX_FILE_MEMBERS, PROVIDER, SECTION, SIDECAR,
    configured_query, decode_capture, fixture_sidecar, formatter_bytes,
    verify_protected_report,
)

TARGET = "@@//app:owner"
LABELS = [TARGET]
BAZEL = "1" * 64
SLUG = "slugcfg-v2:" + "2" * 64
GRAPH = "3" * 64


def rows(*, edits=None, schema=True):
    fields = {name: ["depset", "default", []] for name in FIELDS}
    fields["dep_env"] = ["none"]
    fields["transitive_metadata_outputs"] = [
        "depset", "postorder", [[TARGET, "bazel-out/k/bin", "bazel-out/k/bin/a", False, False, False]],
    ]
    fields.update(edits or {})
    return (json.dumps([SECTION, TARGET, PROVIDER, schema, list(fields.items())]) + "\n").encode("ascii")


class DepInfoTransportTests(unittest.TestCase):
    def setUp(self):
        self.raw = rows()
        self.fixture = {
            "production_edge_profile": "installed_bootstrap",
            "bazel_graph": "/slot/bazel-aquery.json",
            "bazel_graph_sha256": GRAPH,
            "configuration_flags": ["--compilation_mode=opt"],
        }
        self.fixture["dep_info_observable"], _ = fixture_sidecar(
            self.raw, LABELS, BAZEL, self.fixture)
        self.pairing = {
            "production_edge_profile": "installed_bootstrap",
            "edges_equal": True,
            "source_exec_paths": {"edges_equal": True},
            "configuration_pairs": [[BAZEL, SLUG]],
        }
        self.report = {
            "bazel_capture_sha256": hashlib.sha256(self.raw).hexdigest(),
            "bazel_graph_sha256": GRAPH,
            "configuration_pair": [BAZEL, SLUG],
            "configured_rows": 1,
            "matched": True,
            "fields": {name: {"matched": 1, "different": 0, "open": 0} for name in FIELDS},
        }

    def verify(self, *, stdout=None, returncode=0, require_consumer=False):
        if stdout is None:
            stdout = b"running one test\n" + MARKER + json.dumps(self.report).encode() + b"\n"
        return verify_protected_report(stdout, returncode, bazel_raw=self.raw, fixture=self.fixture,
                                       action_pairing=self.pairing, require_direct_alias_consumer=require_consumer)

    def test_exact_selector_formatter_and_sidecar(self):
        self.assertEqual(configured_query(LABELS, BAZEL), f'config(set("{TARGET}"), "{BAZEL}")')
        with self.assertRaises(ValueError):
            configured_query(LABELS, BAZEL[:7])
        with self.assertRaises(ValueError):
            configured_query([TARGET, TARGET], BAZEL)
        with self.assertRaises(ValueError):
            configured_query(['@@//app:x") + //app:other'], BAZEL)
        self.assertEqual(hashlib.sha256(formatter_bytes()).hexdigest(), FORMATTER_SHA256)
        self.assertEqual(self.fixture["dep_info_observable"]["path"], "/slot/" + SIDECAR)
        self.assertEqual(self.verify(), self.report)

    def test_decoder_requires_actual_order_and_bounded_typed_values(self):
        _, captured = decode_capture(self.raw, LABELS, BAZEL)
        self.assertEqual(captured[TARGET][1]["transitive_metadata_outputs"][1], "postorder")
        with self.assertRaises(ValueError):
            decode_capture(self.raw * 2, LABELS, BAZEL)
        with self.assertRaises(ValueError):
            decode_capture(self.raw, ["@@//app:other"], BAZEL)
        wrong = json.loads(self.raw)
        wrong[4].reverse()
        with self.assertRaises(ValueError):
            decode_capture((json.dumps(wrong) + "\n").encode(), LABELS, BAZEL)

    def test_bulk_file_coordinates_still_require_exact_host_validation(self):
        names = [
            [TARGET, "", "external/rules_rust+/file", True, False, False],
            [TARGET, "bazel-out/k/bin", "bazel-out/k/bin/a", False, False, False],
        ]
        def capture(members):
            return rows(edits={"transitive_metadata_outputs": ["depset", "topological", members]})

        _, decoded = decode_capture(capture(names), LABELS, BAZEL)
        self.assertEqual(decoded[TARGET][1]["transitive_metadata_outputs"],
                         ("depset", "topological", tuple(map(tuple, names))))
        bad = (
            (0, "@@//app:x:extra"),
            (1, "bazel-out//k/bin"),
            (2, "bazel-out/k/bin/../a"),
            (2, "bazel-out/k/bin-sibling/a"),
            (2, "bazel-out/k/bin/a\\b"),
            (2, "bazel-out/k/bin/" + "x" * 4096),
            (3, 0),
        )
        for slot, replacement in bad:
            with self.subTest(slot=slot, replacement=repr(replacement)[:60]):
                file = names[1].copy()
                file[slot] = replacement
                with self.assertRaises(ValueError):
                    decode_capture(capture([names[0], file]), LABELS, BAZEL)

    def test_bulk_files_share_the_existing_aggregate_member_bound(self):
        members = [[TARGET, "", f"file{i}", True, False, False] for i in range(MAX_FILE_MEMBERS)]
        edits = {"transitive_metadata_outputs": ["depset", "default", members]}
        _, captured = decode_capture(rows(edits=edits), LABELS, BAZEL)
        self.assertEqual(len(captured[TARGET][1]["transitive_metadata_outputs"][2]), MAX_FILE_MEMBERS)
        edits["dep_env"] = ["file", [TARGET, "", "dep.env", True, False, False]]
        with self.assertRaisesRegex(ValueError, "File coordinate limit"):
            decode_capture(rows(edits=edits), LABELS, BAZEL)

    def test_nested_refusal_and_partial_schema_cannot_match(self):
        self.raw = rows(edits={"direct_crates": ["open", "nested_identity_unavailable", 1, 0]})
        del self.fixture["dep_info_observable"]
        self.fixture["dep_info_observable"], _ = fixture_sidecar(self.raw, LABELS, BAZEL, self.fixture)
        self.report["bazel_capture_sha256"] = hashlib.sha256(self.raw).hexdigest()
        with self.assertRaises(ValueError):
            self.verify()
        self.report["matched"] = False
        self.report["fields"]["direct_crates"] = {"matched": 0, "different": 0, "open": 1}
        self.assertEqual(self.verify(), self.report)
        false_positive = rows(edits={"direct_crates": ["depset", "default", [
            [TARGET, "", "file", True, False, False],
        ]]})
        with self.assertRaises(ValueError):
            decode_capture(false_positive, LABELS, BAZEL)
        _, incomplete = decode_capture(rows(schema=False), LABELS, BAZEL)
        self.assertFalse(incomplete[TARGET][0])

    def test_nested_build_info_body_scope_and_nominal_gate(self):
        from tools.v2_oracle.bootstrap_dep_info import (
            BUILD_INFO_SECTION, BUILD_INFO_FORMATTER_SHA256, nested_build_info_schema,
        )
        def capture(nominal):
            body = [["depset", "default", []], ["none"], ["file",
                    [TARGET, "", "flag", True, False, False]]] + [["none"]] * 4
            value = json.loads(rows(edits={"transitive_build_infos": ["build_infos", "default", [[nominal, body]]]}))
            value[0] = BUILD_INFO_SECTION
            return (json.dumps(value) + "\n").encode()
        schema = nested_build_info_schema()
        self.assertEqual(hashlib.sha256(schema.formatter_bytes()).hexdigest(), BUILD_INFO_FORMATTER_SHA256)
        self.raw = capture(False)
        with self.assertRaises(ValueError):
            decode_capture(self.raw, LABELS, BAZEL)
        del self.fixture["dep_info_observable"]
        self.fixture["dep_info_observable"], captured = schema.fixture_sidecar(
            self.raw, LABELS, BAZEL, self.fixture)
        self.assertIn((TARGET, "", "flag", True, False, False), tuple(schema.file_coordinates(captured)))
        self.report["bazel_capture_sha256"] = hashlib.sha256(self.raw).hexdigest()
        self.report["build_info_members"] = {
            "members": 1, "body": [1,0,0], "nominal": [0,1], "complete": 0,
        }
        with self.assertRaises(ValueError):
            self.verify()
        self.report["matched"] = False
        self.report["fields"]["transitive_build_infos"] = {"matched":0,"different":0,"open":1}
        self.assertEqual(self.verify(), self.report)
        self.report["build_info_members"]["complete"] = 1
        with self.assertRaises(ValueError):
            self.verify()
        self.raw = capture(True)
        del self.fixture["dep_info_observable"]
        self.fixture["dep_info_observable"], _ = schema.fixture_sidecar(self.raw, LABELS, BAZEL, self.fixture)
        self.report["bazel_capture_sha256"] = hashlib.sha256(self.raw).hexdigest()
        self.report["build_info_members"].update(nominal=[1,1], complete=1)
        with self.assertRaisesRegex(ValueError, "nominal conservation"):
            self.verify()
        self.report["fields"]["transitive_build_infos"] = {"matched":1,"different":0,"open":0}
        self.report["matched"] = True
        self.assertEqual(self.verify(), self.report)

    def test_build_info_completion_requires_overlap_on_the_same_member(self):
        from tools.v2_oracle import bootstrap_dep_info as dep

        schema = dep.nested_build_info_schema()
        body = [["depset", "default", []]] + [["none"]] * 6
        partial = [body[0], ["open", "wire_limit", None, None], *body[2:]]
        members = [[True, partial], [False, body]]
        row = json.loads(rows(edits={"transitive_build_infos": ["build_infos", "default", members]}))
        row[0] = schema.SECTION
        self.raw = (json.dumps(row) + "\n").encode()
        del self.fixture["dep_info_observable"]
        self.fixture["dep_info_observable"], _ = schema.fixture_sidecar(
            self.raw, LABELS, BAZEL, self.fixture)
        self.report["bazel_capture_sha256"] = hashlib.sha256(self.raw).hexdigest()
        self.report["matched"] = False
        self.report["fields"]["transitive_build_infos"] = {"matched": 0, "different": 0, "open": 1}
        self.report["build_info_members"] = {
            "members": 2, "body": [1, 0, 1], "nominal": [1, 2], "complete": 0,
        }
        self.assertEqual(self.verify(), self.report)
        # Each column has a match, but there is no fully proved row.
        self.report["build_info_members"]["complete"] = 1
        with self.assertRaisesRegex(ValueError, "nominal conservation"):
            self.verify()

    def test_cache_witnesses_require_pinned_library_and_macro_producers(self):
        from tools.v2_oracle import bootstrap_dep_info as dep

        kinds = dep._crate_kinds(dep.FORMATTER.parents[2])
        self.assertEqual(kinds["@@rules_rust++crate+slug_crates__libc-0.2.189//:libc"], "rlib")
        self.assertEqual(kinds["@@rules_rust++crate+slug_crates__rustversion-1.0.23//:rustversion"], "proc-macro")
        self.assertNotIn(dep.DIRECT_VARIANT_OWNER, kinds)
        self.assertNotIn("@@rules_rust++crate+slug_crates__libc-0.2.189//:build_script_build", kinds)
        schema = dep.direct_variant_schema()
        self.assertEqual(hashlib.sha256(schema.formatter_bytes()).hexdigest(), schema.FORMATTER_SHA256)
        record = json.loads(rows())
        record[1] = dep.DIRECT_VARIANT_OWNER
        record[0] = "slug-dep-info-observable-direct-variants-v3"
        with self.assertRaises(ValueError):
            schema.decode_capture((json.dumps(record) + "\n").encode(), [record[1]], BAZEL)

    def test_rejects_unpaired_stale_or_malformed_report(self):
        pairing = self.pairing
        for edits in ({"edges_equal": False}, {"configuration_pairs": [[BAZEL, SLUG], [BAZEL, SLUG]]},
                      {"source_exec_paths": {"edges_equal": False}}):
            self.pairing = {**pairing, **edits}
            with self.assertRaises(ValueError):
                self.verify()
        self.pairing = pairing
        with self.assertRaises(ValueError):
            self.verify(returncode=1)
        raw = MARKER + json.dumps(self.report).encode() + b"\n"
        with self.assertRaises(ValueError):
            self.verify(stdout=raw * 2)
        with self.assertRaises(ValueError):
            self.verify(stdout=raw.replace(b'"matched": true', b'"matched": true, "matched": true'))
        original = copy.deepcopy(self.report)
        for key, value in (("bazel_capture_sha256", GRAPH), ("bazel_graph_sha256", BAZEL),
                           ("configured_rows", True), ("configuration_pair", [BAZEL, BAZEL])):
            self.report = {**original, key: value}
            with self.assertRaises(ValueError):
                self.verify()
        self.report = original
        self.fixture["dep_info_observable"]["path"] = "/slot/untrusted"
        with self.assertRaises(ValueError):
            self.verify()



    def test_direct_variants_keep_prior_scope_and_partial_field(self):
        from tools.v2_oracle import bootstrap_dep_info as dep
        schema = dep.direct_variant_schema()
        self.assertEqual(len(schema.formatter_bytes()), schema.FORMATTER_BYTES)
        self.assertEqual(len(dep.nested_build_info_schema().formatter_bytes()), dep.BUILD_INFO_FORMATTER_BYTES)
        file = ["@@//pkg:crate", "bazel-out/cfg/bin", "bazel-out/cfg/bin/pkg/lib.rlib", False, False, False]
        raw = ["direct_aliases", "default", [["crate", "@@//pkg:crate", file, None, False]]]
        row = dep._field("direct_crates", raw, build_infos=True, direct_variants=True)
        self.assertEqual(list(dep._file_coordinates(row)), [tuple(file)])
        with self.assertRaises(ValueError):
            dep._field("direct_crates", raw, build_infos=True)
        with self.assertRaises(ValueError):
            dep._field("direct_crates", ["direct_aliases", "default", [["crate", "@@//other:crate", file, None, False]]],
                       build_infos=True, direct_variants=True)

    def test_cache_alias_consumer_requires_the_same_ordered_rustc_roles(self):
        from tools.v2_oracle import bootstrap_dep_info as dep
        output = ["@@//pkg:lib", "bazel-out/k/bin", "bazel-out/k/bin/pkg/lib.rlib", False, False, False]
        fields = json.loads(rows(edits={
            "direct_crates": ["direct_aliases", "default", [["lib", output[0], output, None, False]]],
        }))[4]
        self.raw = (json.dumps([dep.DIRECT_VARIANT_SECTION, dep.DIRECT_VARIANT_OWNER,
                                PROVIDER, True, fields]) + "\n").encode("ascii")
        self.fixture.pop("dep_info_observable")
        self.fixture["dep_info_observable"], _ = dep.direct_variant_schema().fixture_sidecar(
            self.raw, [dep.DIRECT_VARIANT_OWNER], BAZEL, self.fixture)
        self.report.update(
            bazel_capture_sha256=hashlib.sha256(self.raw).hexdigest(), matched=False,
            build_info_members=dict(members=0, body=[0, 0, 0], nominal=[0, 0], complete=0),
            direct_alias_members=dict(members=1, body=[1, 0, 0], nominal=[1, 1], consumer=False),
        )
        self.report["fields"]["direct_crates"] = dict(matched=0, different=0, open=1)
        stats = self.report["direct_alias_members"]
        self.assertFalse(self.verify()["direct_alias_members"]["consumer"])
        with self.assertRaisesRegex(ValueError, "lack Rustc consumption"):
            self.verify(require_consumer=True)

        stats.update(consumer=True, roles_sha256="a" * 64)
        attachment = {"path": "/slot/rustc-cache-contributors.json", "sha256": "b" * 64}
        self.fixture["rustc_wrapper"] = {"contributors": attachment}
        roles = dict(members=1, branch="metadata", sha256=stats["roles_sha256"])
        proof = dict(matched=True, scope="cache_rustc_contributor_groups",
                     direct_alias_roles=roles, sha256=attachment["sha256"], bazel_action=4, slug_action=5)
        self.pairing.update(bazel_graph_sha256=GRAPH, cache_rustc_contributor_groups=proof,
                            cache_rustc_wrapper_arg_files=dict(matched=True, bazel_action=4, slug_action=5))
        self.assertFalse(self.verify(require_consumer=True)["matched"])
        for row, key, wrong in (
            (self.pairing, "bazel_graph_sha256", "0" * 64),
            (self.fixture["rustc_wrapper"], "contributors", None),
            (attachment, "path", "/elsewhere/rustc-cache-contributors.json"),
            (proof, "sha256", "0" * 64), (proof, "matched", False), (proof, "slug_action", 6),
            (proof, "direct_alias_roles", None), (roles, "members", True),
            (roles, "sha256", "0" * 64), (stats, "nominal", [1, 0]),
            (stats, "body", [0, 0, 1]), (stats, "roles_sha256", None),
        ):
            with self.subTest(key=key):
                original, row[key] = row[key], wrong
                try:
                    with self.assertRaises(ValueError):
                        self.verify()
                finally:
                    row[key] = original


if __name__ == "__main__":
    unittest.main()
