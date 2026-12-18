import json
import unittest
from tools.v2_oracle import typed_graph_capture as typed


def _projection():
    config = "a" * 64
    prefix = f"bazel-out/slugcfg-v2-{config}/bin/"
    primary = prefix + "libcache.rlib"
    return {
        "version": 1, "owner": "@@//app/slug_reapi_cache_v2:slug_reapi_cache_v2",
        "configuration": "slugcfg-v2:" + config,
        "action_count": 12, "action": 7, "local": 1, "producer_sha256": "b" * 64,
        "declarations_sha256": "c" * 64, "prerequisite_count": 2, "prerequisite_sha256": "d" * 64,
        "primary": primary, "path": primary + "-0.params", "argument": 5,
        "digest": "e" * 64 + "/23", "lines": 2, "argv_sha256": "f" * 64,
        "outputs": [primary, prefix + "libcache.rmeta"],
    }


def _encode(key, value):
    return json.dumps({key: value}, separators=(",", ":")).encode("ascii") + b"\n"


class Stage1CacheRustcWitnessTest(unittest.TestCase):
    def test_projection_requires_full_same_graph_authority(self):
        row = _projection()
        declarations = {"rows": 24, "sha256": row["declarations_sha256"]}
        prerequisites = row["prerequisite_count"], row["prerequisite_sha256"]
        def decode(value):
            return typed.decode_cache_rustc_parameter_projection(
                _encode("slug_cache_rustc_parameter_projection", value), declarations, prerequisites,
            )
        self.assertEqual(decode(row), row)
        for change in (
            {"owner": "@@//foreign:cache"},
            {"configuration": "slugcfg-v2:" + "0" * 64},
            {"local": 8},
            {"action": 12},
            {"prerequisite_sha256": "0" * 64},
            {"declarations_sha256": "0" * 64},
            {"outputs": [row["outputs"][1], row["primary"]]},
            {"outputs": [row["primary"], row["primary"]]},
            {"outputs": [row["primary"], "bazel-out/foreign/bin/cache"]},
        ):
            with self.subTest(change=change), self.assertRaises(ValueError):
                decode({**row, **change})
        raw = _encode("slug_cache_rustc_parameter_projection", row)
        for invalid in (raw + raw, b"", raw[:-2] + b" " * 4096 + b"}\n"):
            with self.assertRaises(ValueError):
                typed.decode_cache_rustc_parameter_projection(invalid, declarations, prerequisites)

    def test_paired_packet_validates_exact_same_render_anchors(self):
        row = _projection()
        declaration = {
            "version": 1, "verb": "aquery", "section": "aquery_declarations",
            "rows": 24, "visits": 30, "encoded_bytes": 256, "sha256": row["declarations_sha256"],
        }
        prerequisites = {
            "version": 1, "declarations_sha256": row["declarations_sha256"],
            "count": row["prerequisite_count"], "sha256": row["prerequisite_sha256"],
        }
        packet = {"status": "projection_only", "packet": [
            _encode("slug_graph_receipt", declaration).decode().strip(),
            _encode("slug_aquery_prerequisites", prerequisites).decode().strip(),
            _encode("slug_cache_rustc_parameter_projection", row).decode().strip(),
        ]}
        link = {key: row[key] for key in (
            "declarations_sha256", "configuration", "primary", "path", "digest",
            "argument", "lines", "argv_sha256",
        )}
        link.update(matched=True, scope="cache_rustc_same_render_parameter", slug_action=row["action"])
        decode = typed.decode_cache_rustc_stage1_projection_packet
        self.assertEqual(decode(packet, link)["projection"], row)
        for change in ({"slug_action": 8}, {"matched": False}, {"argument": True},
                       {"digest": "0"*64 + "/23"}, {"configuration": "slugcfg-v2:" + "0"*64}):
            self.assertIs(decode(packet, {**link, **change})["matched"], False)
        self.assertIs(decode({"status":"open","reason":"render_unavailable"}, link)["matched"], False)
        for bad in (
            {**packet, "packet": [*packet["packet"], packet["packet"][2]]},
            {**packet, "packet": [packet["packet"][0], packet["packet"][0], packet["packet"][2]]},
            {**packet, "packet": [packet["packet"][0], packet["packet"][1], packet["packet"][2] + "\n"]},
            {**packet, "packet": [packet["packet"][0], packet["packet"][1], packet["packet"][2] + " "*4096]},
            {**packet, "packet": [packet["packet"][0], _encode("slug_aquery_prerequisites",
                {**prerequisites, "sha256": "0"*64}).decode().strip(), packet["packet"][2]]},
        ):
            with self.assertRaises(ValueError):
                decode(bad, link)
