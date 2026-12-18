import copy
import hashlib
import json
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

from tools.v2_oracle import bazel_compact_log as log, bootstrap_cache_rustc_graph as graph
from tools.v2_oracle.bootstrap_cache_rustc_execution import (
    CacheRustcExecutionLane, DecoderImages, compact_decoder_exit,
)


class LogicalWordTests(unittest.TestCase):
    def test_logical_word_companion_keeps_order_and_only_exact_primary_output(self):
        primary = "bazel-out/target/bin/cache.rlib"
        argv = ["wrapper", "--output-file", primary, "--", "rustc", "source.rs", "--emit=link=" + primary, "-C", "opt-level=3"]
        row = graph.logical_word_row(argv, 5, primary, 3, "a" * 64)
        assert row["primary_roles"] == [[2, "wrapper_output"], [6, "emit_link"]]
        raw = hashlib.sha256(b"slug.stage103.logical-argv\0v1")
        for word in argv:
            encoded = word.encode("utf-8")
            raw.update(len(encoded).to_bytes(4, "big"))
            raw.update(encoded)
        assert row["logical_sha256"] == raw.hexdigest()
        assert row["word_sha256s"] == "".join(hashlib.sha256(word.encode()).hexdigest() for word in argv)
        repeated = argv + [argv[6]]
        assert graph.logical_word_row(repeated, 5, primary, 3, "a" * 64)["primary_roles"] == [[2, "wrapper_output"]]
        assert graph.logical_word_row(argv, 5, primary + ".foreign", 3, "a" * 64)["primary_roles"] == []
        assert graph.logical_word_row(list(reversed(argv)), 5, primary, 3, "a" * 64)["logical_sha256"] != row["logical_sha256"]


    def test_directory_roles_require_tree_membership_and_exact_substitution_key(self):
        broad, narrow, paths = _fixture()
        name = "bazel-out/target/bin/out_dir"
        for data in (broad, narrow):
            parent = 0
            for component in name.split("/"):
                ident = len(data["pathFragments"]) + 1
                data["pathFragments"].append({"id": ident, "label": component, "parentId": parent})
                parent = ident
            data["artifacts"].append({"id": 8, "pathFragmentId": parent, "isTreeArtifact": True})
            data["depSetOfFiles"][0]["directArtifactIds"].append(8)
        broad["actions"].append({**broad["actions"][1], "mnemonic": "CargoBuildScriptRun", "primaryOutputId": 8, "outputIds": [8]})
        argv = narrow["actions"][0]["arguments"]
        argv[1:1] = ["--out-dir", name, "--subst", name + "=" + name, "--subst", "foreign=" + name,
                     "--subst", paths[1] + "=" + paths[1]]
        raw = _encode(broad)
        captured = []
        graph.decode_capture(raw, hashlib.sha256(raw).hexdigest(), _encode(narrow),
                             include_path_roles=True, logical_words=captured.append)
        row, = captured[0]["actions"]
        assert row["directory_roles"] == [[2, "out_dir", 8], [4, "subst_dir", 8]]

    def test_ordered_env_roles_require_declared_generated_files(self):
        broad, narrow, paths = _fixture()
        argv = narrow["actions"][0]["arguments"]
        argv[1:1] = ["--env-file", paths[1], "--env-file", paths[1], "--env-file", "unowned.txt"]
        argv.extend(["--out-dir=" + paths[5].rsplit("/", 1)[0], "--remap-path-prefix=bazel-out/target/bin/="])
        raw = _encode(broad)
        captured = []
        graph.decode_capture(raw, hashlib.sha256(raw).hexdigest(), _encode(narrow),
                             include_path_roles=True, logical_words=captured.append)
        row, = captured[0]["actions"]
        assert row["env_files"] == [[2, 2], [4, 2]]
        assert row["primary_roles"] == [[len(argv)-2, "primary_out_dir"], [len(argv)-1, "primary_bin_remap"]]

    def test_logical_companion_is_bound_to_the_unchanged_v2_capture(self):
        broad, narrow, _ = _fixture()
        raw = _encode(broad)
        digest = hashlib.sha256(raw).hexdigest()
        base = graph.decode_capture(raw, digest, _encode(narrow), include_path_roles=True)
        captured = []
        observed = graph.decode_capture(raw, digest, _encode(narrow), include_path_roles=True,
                                        logical_words=captured.append)
        self.assertEqual(observed, base)
        self.assertEqual(len(captured), 1)
        self.assertEqual(captured[0]["wrapper_sha256"], hashlib.sha256(json.dumps(base, sort_keys=True,
            separators=(",", ":")).encode("ascii")).hexdigest())
        row, = captured[0]["actions"]
        self.assertEqual(row["primary_artifact"], base["actions"][0]["primary_artifact"])
        self.assertEqual(row["argv_sha256"], base["actions"][0]["argv_sha256"])
        self.assertEqual(len(row["word_sha256s"]), 64 * len(narrow["actions"][0]["arguments"]))
        with self.assertRaises(ValueError):
            graph.decode_capture(raw, digest, _encode(narrow), logical_words=captured.append)


IMAGES = DecoderImages((Path("/reviewed/zstd"), "a" * 64 + "/128"),
                       (Path("/reviewed/libzstd.so"), "b" * 64 + "/256"))


def _fixture():
    paths = (
        "bazel-out/tool/bin/process_wrapper",
        "bazel-out/target/bin/args",
        "bazel-out/tool/bin/sysroot/bin/rustc",
        "bazel-out/tool/bin/sysroot/rust.sysroot",
        graph.SOURCE_ROOT,
        "bazel-out/target/bin/cache.rlib",
        "bazel-out/target/bin/repeated",
    )
    fragments, artifacts = [], []
    for artifact, path in enumerate(paths, 1):
        parent = 0
        for label in path.split("/"):
            ident = len(fragments) + 1
            fragments.append({"id": ident, "label": label, "parentId": parent})
            parent = ident
        artifacts.append({"id": artifact, "pathFragmentId": parent})
    targets = [
        {"id": 1, "label": graph.WRAPPER_OWNER},
        {"id": 2, "label": graph.SELECTED_OWNER},
        {"id": 3, "label": "@@rules_rust+//rust:toolchain"},
    ]
    configurations = [
        {"id": 1, "checksum": "a" * 64, "isTool": True},
        {"id": 2, "checksum": "b" * 64},
    ]

    def action(mnemonic, target, config, artifact, **extra):
        return {"mnemonic": mnemonic, "targetId": target, "configurationId": config,
                "executionPlatform": "@@//:platform", "actionKey": "c" * 64,
                "primaryOutputId": artifact, "outputIds": [artifact], **extra}

    repeated = action("Symlink", 3, 1, 7)
    selected = action("Rustc", 2, 2, 6, inputDepSetIds=[1])
    broad = {
        "targets": targets, "configuration": configurations, "artifacts": artifacts,
        "pathFragments": fragments,
        "depSetOfFiles": [{"id": 1, "directArtifactIds": [1, 2, 3, 5]}],
        "actions": [
            action("Rustc", 1, 1, 1), action("FileWrite", 3, 1, 2),
            action("ExecutableSymlink", 3, 1, 3), action("FileWrite", 3, 1, 4),
            repeated, copy.deepcopy(repeated), selected,
        ],
    }
    narrow = copy.deepcopy(broad)
    narrow["actions"] = [{**selected, "arguments": [
        paths[0], "--arg-file", paths[1], "--", paths[2], paths[4],
        "--sysroot=bazel-out/tool/bin/sysroot",
    ]}]
    return broad, narrow, paths


def _encode(graph):
    return json.dumps(graph, separators=(",", ":")).encode("ascii")


def _join(broad, narrow, lane):
    raw = _encode(broad)
    return graph.decode_capture(raw, hashlib.sha256(raw).hexdigest(), _encode(narrow),
                                include_path_roles=True, execution=lane)


class BootstrapCacheRustcExecutionTest(unittest.TestCase):
    def test_exact_graph_selection_and_independent_pair_verdict(self):
        broad, narrow, paths = _fixture()
        lane = CacheRustcExecutionLane(5, IMAGES)
        report = _join(broad, narrow, lane)
        selection, artifact, argv_sha = lane.selected
        self.assertEqual((lane.ordinal, artifact, selection.primary, selection.outputs),
                         (5, 6, paths[5], (paths[5],)))
        self.assertEqual(selection.arguments, tuple(narrow["actions"][0]["arguments"]))
        self.assertEqual(report["actions"][0]["argv_sha256"], argv_sha)
        self.assertEqual(report["actions"][0]["source_root"], [5, 5])
        self.assertEqual(report["actions"][0]["sysroot_donor"], [6, 4, 3])

        # Captured raw execution can only be bound by this exact paired sidecar.
        sidecar = hashlib.sha256(json.dumps(report, sort_keys=True, separators=(",", ":"))
                                .encode("ascii")).hexdigest()
        lane.base = Path("/private/bazel")
        lane.base_fd = 19
        lane.invocation = "a8dd4841-86dc-4043-a67b-000000000001"
        parameter = b"exact logical parameters\n"
        output = b"exact archive"
        digest = lambda data: log.Digest(hashlib.sha256(data).hexdigest(), len(data))
        captured = {selection.primary: {
            "parameter_bytes": parameter, "parameter_argument": 1,
            "parameter_digest": digest(parameter),
            "outputs": [(selection.primary, digest(output), 0o644)],
        }}
        stamp = SimpleNamespace(st_dev=2, st_ino=3)
        events = []
        with (patch.object(log, "read_owned_compact", return_value=captured) as readback,
              patch("os.fstat", return_value=stamp), patch.object(Path, "lstat", return_value=stamp),
              patch("os.close") as close,
              patch("tools.v2_oracle.bootstrap_cache_rustc_execution.pinned_compact_decoder") as decoder):
            lane.capture(lane.base, lane.base / "execroot/main", report,
                         report["release_graph_sha256"], Mock(),
                         lambda phase, **row: events.append((phase, row)))
            decoder_input = object()
            decode = readback.call_args.args[-1]
            decode(decoder_input)
            self.assertIs(decoder.call_args.args[0], decoder_input)
            self.assertIs(decoder.call_args.args[2], IMAGES)
        close.assert_called_once_with(19)
        self.assertIsNone(lane.base_fd)
        self.assertEqual(readback.call_args.args[:-1],
                         (19, lane.LOG, "execroot/main", lane.invocation, (selection,)))
        self.assertEqual(events, [("bazel_cache_rustc_execution", lane.report)])
        self.assertEqual(lane.report["status"], "captured")
        self.assertEqual(lane.sidecar_sha256, sidecar)
        self.assertEqual(lane.report["argv_sha256"], argv_sha)
        self.assertEqual(lane.report["param"], [1, 1, digest(parameter).sha256, len(parameter)])
        pair = {"matched": True, "bazel_action": 5, "slug_action": 9,
                "sidecar_sha256": sidecar}
        self.assertEqual(lane.verdict(pair, pair)["status"], "bound")
        for change in ({"sidecar_sha256": "0" * 64}, {"bazel_action": 6},
                       {"slug_action": 10}, {"matched": False}):
            with self.subTest(change=change):
                self.assertEqual(lane.verdict(pair, {**pair, **change})["status"], "open")

        wrong = CacheRustcExecutionLane(6, IMAGES)
        _join(broad, narrow, wrong)
        self.assertIsNone(wrong.selected)
        self.assertIsNone(wrong.ordinal)

    def test_ordinal_alone_does_not_authenticate_graph_or_outputs(self):
        broad, narrow, _ = _fixture()
        altered = copy.deepcopy(narrow)
        altered["actions"][0]["actionKey"] = "d" * 64
        with self.assertRaisesRegex(ValueError, "differ across captures"):
            _join(broad, altered, CacheRustcExecutionLane(5, IMAGES))

        altered = copy.deepcopy(broad)
        altered["actions"][5]["actionKey"] = "d" * 64
        with self.assertRaisesRegex(ValueError, "repeated Symlink"):
            _join(altered, narrow, CacheRustcExecutionLane(5, IMAGES))

        # Two artifacts at one physical output path are ambiguous even when
        # the selected action's own output set still matches the narrow graph.
        altered = copy.deepcopy(broad)
        altered["artifacts"][6]["pathFragmentId"] = altered["artifacts"][5]["pathFragmentId"]
        with self.assertRaisesRegex(ValueError, "ambiguous compact physical output"):
            _join(altered, narrow, CacheRustcExecutionLane(5, IMAGES))

    def test_decoder_classification_never_relays_stderr(self):
        for code, stderr, expected in (
            (1, b"zstd: can't stat /private/name", "input_stat"),
            (1, b"truncated: premature end", "truncated_input"),
            (1, b"private unrecognized text", "other"),
            (1, b"", "silent"),
            (-9, b"private", "signal"),
        ):
            with self.subTest(code=code, expected=expected):
                refusal = compact_decoder_exit(code, stderr)
                self.assertEqual((str(refusal), refusal.exit_code), (expected, code))


class BootstrapAqueryTerminalAllowanceTest(unittest.TestCase):
    def test_expanded_authored_visits_do_not_widen_required_receipt_limits(self):
        from tools.v2_oracle import typed_graph_capture as typed

        def row(section, visits, verb="aquery", rows=1, encoded_bytes=32):
            return json.dumps({"slug_graph_receipt": {"version":1, "verb":verb, "section":section,
                "rows":rows, "visits":visits, "encoded_bytes":encoded_bytes, "sha256":"a"*64}},
                separators=(",", ":")).encode() + b"\n"

        declared = row("aquery_declarations", 1_000_000)
        authored = row("aquery_authored_args", 7_000_000)
        self.assertEqual(typed.decode_sections(declared + authored, "aquery")[0]["aquery_authored_args"]["visits"], 7_000_000)
        self.assertEqual(typed.decode_sections(row("aquery_authored_args", 8_000_000), "aquery")[0]["aquery_authored_args"]["visits"], 8_000_000)
        for data, verb in (
            (declared + row("aquery_authored_args", 7_000_001), "aquery"),
            (row("aquery_authored_args", 8_000_001), "aquery"),
            (row("aquery_action_fields", 2_000_001), "aquery"),
            (declared + row("aquery_action_fields", 1_000_001), "aquery"),
            (row("aquery_authored_args", 2_000_001, verb="cquery"), "cquery"),
            (row("aquery_authored_args", 2_000_000, rows=2_000_001), "aquery"),
            (row("aquery_authored_args", 2_000_000, encoded_bytes=(64 << 20)+1), "aquery"),
        ):
            with self.subTest(verb=verb, wire=data):
                with self.assertRaises(ValueError):
                    typed.decode_sections(data, verb)


class BootstrapCacheRustcContributorTest(unittest.TestCase):
    def test_configured_contributor_carrier_preserves_order_and_refuses_ambiguous_members(self):
        from tools.v2_oracle import bootstrap_cache_rustc_contributors as carrier
        import json

        def file(owner, name):
            path = "bazel-out/CFG/bin/pkg/" + name
            return [owner, "bazel-out/CFG/bin", path, path.rpartition("/")[0]]

        a = file("@@//pkg:a", "liba.rlib")
        meta = file("@@//pkg:a", "liba.rmeta")
        b = file("@@//pkg:b", "libb.rlib")
        rows = [[True, "renamed", a, meta, True], [False, "b", b, None, False]]
        payload = {"version": 1, "target": carrier.OWNER,
                   "primary": file(carrier.OWNER, "libcache.rlib"), "direct": rows,
                   "union": rows, "dirnames": [a, b, a]}
        argv = ["wrapper", "--", "compiler", "--extern=renamed=" + meta[2], "--extern=b=" + b[2],
                "-Ldependency=" + a[3], "--end"]
        def resolve(row, required):
            return {a[2]: (10, 1, "Rustc"), meta[2]: (11, 1, "Rustc"), b[2]: (12, 2, "Rustc")}[row[2]]
        def selected():
            return carrier.select(json.dumps(payload).encode(), argv, payload["primary"][2], resolve, lambda *_: None, delimiter=1)
        result = selected()
        assert result["extern"] == [[True, "renamed", 10, 11, 1, 0], [False, "b", 12, 12, 0, 1]]
        assert result["dirnames"] == [[10, 0], [12, 0], [10, 0]]
        assert result["extern_range"] == [3, 5] and result["dirname_range"] == [5, 6]
        # The same emitted unique words can hide a second ordered member; neither
        # candidate authorizes an exact ordered provider/producer witness.
        payload["union"] = [rows[0], rows[0], rows[1]]
        try:
            selected()
        except ValueError:
            pass
        else:
            raise AssertionError("accepted ambiguous ordered contributors")
        # A second File owner cannot collapse to the same physical path.
        payload["union"] = rows
        foreign = ["@@//pkg:foreign", *a[1:]]
        payload["dirnames"] = [a, foreign]
        with self.assertRaisesRegex(ValueError, "ambiguous Rustc contributor File coordinate"):
            selected()
        payload["dirnames"] = [payload["primary"]]
        with self.assertRaisesRegex(ValueError, "ambiguous Rustc contributor File coordinate"):
            selected()


class BootstrapFamilyCommandCaptureTest(unittest.TestCase):
    def test_family_capture_requires_full_paired_roster_and_inputs(self):
        from tools.v2_oracle import bootstrap_action_family_commands as family
        broad, narrow, _ = _fixture()
        broad["targets"] = [{"id":1,"label":"@@//pkg:cargo","ruleClassId":1},
                            {"id":2,"label":"@@//pkg:cc","ruleClassId":2}]
        broad["ruleClasses"]=[{"id":1,"name":"cargo_build_script"},{"id":2,"name":"cc_library"}]
        broad["actions"]=[{"mnemonic":"CargoBuildScriptRun","targetId":1,"configurationId":2,
            "executionPlatform":"@@//:platform","actionKey":"c"*64,"primaryOutputId":6,"outputIds":[6],"inputDepSetIds":[1]},
            {"mnemonic":"CppCompile","targetId":2,"configurationId":2,"executionPlatform":"@@//:platform",
            "actionKey":"d"*64,"primaryOutputId":7,"outputIds":[7],"inputDepSetIds":[1],"discoversInputs":True}]
        narrow=copy.deepcopy(broad)
        narrow["actions"][0]["arguments"]=["runner","--script=script"]
        narrow["actions"][1]["arguments"]=["compiler","-c","source"]
        raw=_encode(broad); sha=hashlib.sha256(raw).hexdigest()
        result=json.loads(family.decode(raw,sha,_encode(narrow)))
        self.assertEqual(result["roster"],{"CargoBuildScriptRun":1,"CppCompile":1})
        self.assertEqual([row["primary_artifact"] for row in result["actions"]],[6,7])
        self.assertEqual(result["actions"][1]["argv"],["compiler","-c","source"])
        partial=copy.deepcopy(narrow);partial["actions"].pop()
        with self.assertRaises(ValueError):family.decode(raw,sha,_encode(partial))
        foreign=copy.deepcopy(narrow);foreign["depSetOfFiles"][0]["directArtifactIds"].pop()
        with self.assertRaises(ValueError):family.decode(raw,sha,_encode(foreign))
        foreign=copy.deepcopy(narrow);foreign["actions"][0]["actionKey"]="f"*64
        with self.assertRaises(ValueError):family.decode(raw,sha,_encode(foreign))
