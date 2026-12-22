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
    def test_transitive_crates_keep_order_across_shared_search_directories(self):
        from tools.v2_oracle import bootstrap_cache_rustc_contributors as carrier

        def file(owner, name):
            root = "bazel-out/k/bin"
            path = root + "/" + name
            return [owner, root, path, path.rpartition("/")[0]]

        files = [file("@@//pkg:" + name[-1], name) for name in ("a/x", "a/y", "b/z", "a/w")]
        outputs = [(*row[:3], False, False, False) for row in files]
        aliases = [[True, "x", files[0], None, False]]
        capture = dict(version=1, target=carrier.OWNER, primary=file(carrier.OWNER, "bin/cache"),
                       direct=aliases, union=aliases, dirnames=files)
        configuration, wrapper, logical = ("1" * 64, "2" * 64, "3" * 64)
        fixture = dict(rustc_wrapper=dict(sha256=wrapper, logical_words=dict(sha256=logical)),
                       dep_info_observable=dict(configuration=configuration))
        words = dict(matched=True, bazel_action=4, slug_action=5, bazel_primary=91, sidecar_sha256=logical)
        proof = dict(bazel_action=4, slug_action=5, members=[1, 4],
                     ranges=[[[3, 4], [4, 6]], [[6, 7], [7, 9]]])
        pairing = dict(cache_rustc_logical_words=words, cache_rustc_contributor_groups=proof)
        selected = dict(primary_artifact=91, configuration_checksum=configuration, dirname_range=[4, 6],
                        dirnames=[[10, 0], [11, 0], [12, 1], [13, 0]])
        sidecar = dict(version=1, scope="bazel_only", wrapper_sha256=wrapper,
                       logical_words_sha256=logical, selected=selected)

        def verify(*, stale_capture=False, stale_proof=False):
            raw = json.dumps(capture).encode()
            selected["configured_sha256"] = "0" * 64 if stale_capture else hashlib.sha256(raw).hexdigest()
            data = json.dumps(sidecar).encode()
            proof["sha256"] = "0" * 64 if stale_proof else hashlib.sha256(data).hexdigest()
            carrier.verify_crate_inputs(raw, data, outputs=outputs, fixture=fixture, pairing=pairing)

        verify()
        with self.assertRaises(ValueError):
            verify(stale_capture=True)
        with self.assertRaises(ValueError):
            verify(stale_proof=True)
        for row, key, wrong in (
            (capture, "dirnames", [files[1], files[0], *files[2:]]),
            (capture, "dirnames", files[:-1]),
            (outputs, 2, ("@@//other:z", *outputs[2][1:])),
            (outputs, 2, (*outputs[2][:4], True, False)),
            (selected["dirnames"], 3, [13, 1]),
            (selected["dirnames"], 3, [10, 0]),
            (selected, "configuration_checksum", "5" * 64),
            (sidecar, "logical_words_sha256", "4" * 64),
            (sidecar, "wrapper_sha256", "4" * 64),
            (words, "bazel_primary", 92),
            (words, "slug_action", 7),
            (proof, "members", [1, 2]),
            (proof["ranges"][1], 1, [7, 11]),
        ):
            with self.subTest(key=key, wrong=wrong):
                original, row[key] = row[key], wrong
                try:
                    with self.assertRaises(ValueError):
                        verify()
                finally:
                    row[key] = original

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


class ExactInputMembershipTest(unittest.TestCase):
    @staticmethod
    def _memo():
        from tools.v2_oracle import bootstrap_action_family_commands as family

        def table(a, b, c):
            return {
                "pathFragments": {1: {"label": "pkg"}, 2: {"label": "a", "parentId": 1},
                                  3: {"label": "b", "parentId": 1}, 4: {"label": "café", "parentId": 1},
                                  5: {"label": "d", "parentId": 1}},
                "artifacts": {a: {"pathFragmentId": 2}, b: {"pathFragmentId": 3}, c: {"pathFragmentId": 4},
                              4: {"pathFragmentId": 2}, 5: {"pathFragmentId": 2, "isTreeArtifact": True},
                              6: {"pathFragmentId": 5}},
                "depSetOfFiles": {
                    1: {"directArtifactIds": [a, b]},
                    2: {"directArtifactIds": [a, c]},
                    3: {"directArtifactIds": [a, b, 4]},
                    4: {"directArtifactIds": [a, b, 5]},
                    5: {"directArtifactIds": [5, b]},
                    6: {"directArtifactIds": [a, b], "transitiveDepSetIds": [6]},
                    7: {"directArtifactIds": [float(a), b]},
                    8: {"directArtifactIds": [4, b]},
                    9: {"directArtifactIds": [a, b, c]},
                    10: {"directArtifactIds": [a, b, c, 6]},
                    11: {"directArtifactIds": [a, a]},
                    12: {"directArtifactIds": [b]},
                },
            }

        join = family.FamilyGraphJoin(census=True)
        # Every shared numeric ID refers to a different path in the other graph.
        memo = family.ExactInputMembershipMemo(join, table(1, 2, 3), table(3, 1, 2))

        def members(broad, narrow):
            return memo.members({"inputDepSetIds": [broad]}, {"inputDepSetIds": [narrow]})

        return join, members

    def test_changed_roots_reuse_only_graph_local_ids_and_return_current_broad_ids(self):
        join, members = self._memo()
        self.assertEqual(members(1, 1), {("pkg/a", False): 1, ("pkg/b", False): 2})
        cold = join.spent["path"]
        self.assertEqual(members(2, 2), {("pkg/a", False): 1, ("pkg/café", False): 3})
        # Both graphs must visit the new input, but neither walks pkg/a again.
        self.assertEqual(join.spent["path"] - cold, 4)
        self.assertEqual(join.spent["membership_probe"], 4)  # two hits and two discarded IDs
        self.assertEqual(members(8, 1), {("pkg/a", False): 4, ("pkg/b", False): 2})
        self.assertEqual(members(5, 5), {("pkg/a", True): 5, ("pkg/b", False): 2})

    def test_changed_roots_revalidate_and_any_refusal_drops_both_maps(self):
        for root, reason in ((3, "ambiguous input"), (4, "ambiguous input kind"),
                             (5, "input membership"), (6, "cyclic"), (7, "graph ID"), (True, "graph ID")):
            for pair in ((root, 1), (1, root)):
                with self.subTest(roots=pair):
                    join, members = self._memo()
                    members(1, 1)
                    cold = join.spent["path"]
                    with self.assertRaisesRegex(ValueError, reason):
                        members(*pair)
                    before = join.spent["path"]
                    members(1, 1)
                    self.assertEqual(join.spent["path"] - before, cold)

    def test_membership_transfer_pays_for_hits_and_misses_before_publication(self):
        join, members = self._memo()
        members(1, 1)
        before = join.work
        members(2, 2)
        spent = before - join.work
        for available in (spent, spent - 1):
            join, members = self._memo()
            members(1, 1)
            join.work = available
            if available == spent:
                self.assertEqual(len(members(2, 2)), 2)
            else:
                with self.assertRaisesRegex(ValueError, "graph work"):
                    members(2, 2)
            self.assertEqual(join.work, 0)

    def test_membership_discards_only_above_three_times_the_new_distinct_count(self):
        # Root 11 repeats its only ID. At exactly 3:1 reuse the coordinate
        # on both graphs. At 4:1 drop both maps before decoding any new path.
        for prior in (9, 10):
            join, members = self._memo()
            old = members(prior, prior)
            paths = join.spent["path"]
            before = join.work
            self.assertEqual(members(11, 11), {("pkg/a", False): 1})
            self.assertEqual(old, {})
            self.assertEqual(join.cache_hits[3], 2 if prior == 9 else 0)
            self.assertEqual(join.spent["path"] - paths, 0 if prior == 9 else 4)
            if prior == 10:
                self.assertNotIn("membership_probe", join.spent)
                cost = before - join.work
        for budget in (cost, cost - 1):
            join, members = self._memo()
            members(10, 10)
            join.work = budget
            if budget == cost:
                self.assertEqual(members(11, 11), {("pkg/a", False): 1})
            else:
                with self.assertRaisesRegex(ValueError, "graph work"):
                    members(11, 11)
            self.assertEqual(join.work, 0)
        _, members = self._memo()
        members(10, 10)
        with self.assertRaisesRegex(ValueError, "input membership"):
            members(11, 12)

    def test_carried_coordinate_still_consumes_membership_scratch(self):
        from tools.v2_oracle import bootstrap_action_family_commands as family

        quote = sum(len(path.encode()) + 128 for path in ("pkg/a", "pkg/café"))
        for cap in (quote, quote - 1):
            with self.subTest(cap=cap), patch.object(family, "MAX_SIDECAR", cap):
                _, members = self._memo()
                members(1, 1)
                if cap == quote:
                    self.assertEqual(len(members(2, 2)), 2)
                else:
                    with self.assertRaisesRegex(ValueError, "scratch bound"):
                        members(2, 2)


class BootstrapFamilyCommandCaptureTest(unittest.TestCase):
    def test_ordered_replay_projects_exact_ids_in_render_order(self):
        from tools.v2_oracle import bootstrap_action_family_commands as family

        def frame(primary, bazel, slug, words):
            return b"".join(i.to_bytes(4, "big") for i in (primary, bazel, slug, words)) + b"x" * 32

        def compact(*frames):
            return b"".join(row[:4] + row[6:8] + row[10:12] + row[16:] for row in frames).hex()

        def digest(*frames):
            return hashlib.sha256(b"slug.stage103.ordered-rustc-family\0v1" +
                                  b"".join(row[4:] for row in frames)).hexdigest()

        a, b, c = frame(30, 1, 3, 4), frame(10, 2, 5, 7), frame(20, 3, 6, 9)
        expected = {30: (1, 4), 10: (2, 7), 20: (3, 9), 40: (4, 8)}
        report = {"complete": 3, "complete_frames": compact(a, b, c), "complete_sha256": digest(a, b, c)}
        replay = family.ordered_subset_sha256
        self.assertEqual(replay(report, expected, [20, 30]), digest(a, c))
        for ids in ([10, 10], [10, 40], [True], []):
            with self.assertRaises(ValueError):
                replay(report, expected, ids)
        for invalid in (None, "", compact(a, c), compact(a, c, b), compact(a, b, c).upper(), (a + b + c).hex()):
            with self.assertRaises(ValueError):
                replay({**report, "complete_frames": invalid}, expected, [30])
        for wrong in (a, frame(40, 4, 3, 8), frame(10, 2, 5, 8), frame(10, 1, 5, 7)):
            changed = {**report, "complete_frames": compact(a, wrong, c), "complete_sha256": digest(a, wrong, c)}
            with self.assertRaises(ValueError):
                replay(changed, expected, [30])
        for entry in ((True, 4), (2, False), (2, 6), (2, 4097), None):
            with self.assertRaises(ValueError):
                replay(report, {**expected, 10: entry}, [30])
        # The ordinals fit in two bytes, the primary need not.
        high = 0xffffffff
        for left, right in ((8191, 513), (8192, 513), (0, 8192)):
            row = frame(high, left, right, 4096)
            wire = {"complete": 1, "complete_frames": compact(row), "complete_sha256": digest(row)}
            if left == 8191:
                self.assertEqual(replay(wire, {high: (left, 4096)}, [high]), digest(row))
            else:
                with self.assertRaises(ValueError):
                    replay(wire, {high: (left, 4096)}, [high])
        rows = [frame(i + 1, i, i, 1) for i in range(410)]
        held = {i + 1: (i, 1) for i in range(410)}
        for count in (409, 410):
            wire = {"complete": count, "complete_frames": compact(*rows[:count]),
                    "complete_sha256": digest(*rows[:count])}
            if count == 409:
                self.assertEqual(replay(wire, held, [1]), digest(rows[0]))
            else:
                with self.assertRaises(ValueError):
                    replay(wire, held, [1])

    def test_ordered_windows_share_only_the_same_paired_controls(self):
        from tools.v2_oracle import bootstrap_action_family_commands as family

        def window(*rows):
            data = bytearray()
            sha = hashlib.sha256(b"slug.stage103.ordered-rustc-family\0v1")
            expected = {}
            for key, bazel, slug in rows:
                expected[key] = (bazel, 8)
                data.extend(key.to_bytes(4, "big") + bazel.to_bytes(2, "big") + slug.to_bytes(2, "big") + bytes(32))
                sha.update(bazel.to_bytes(4, "big") + slug.to_bytes(4, "big") + (8).to_bytes(4, "big") + bytes(32))
            return dict(requested=len(rows), compared=len(rows), complete=len(rows), refused=0,
                        complete_frames=data.hex(), complete_sha256=sha.hexdigest()), expected

        a, b = (12, 1, 4), (13, 2, 3)
        base = window(a, (14, 5, 8), b)
        second = window(a, b, (15, 6, 7))
        third = window((16, 7, 6), a, b)
        coverage = family.ordered_window_coverage
        self.assertEqual(coverage([base, second, third], [13, 12]), 5)
        self.assertEqual(coverage([base, second], [12, 13]), 4)
        fourth = window(a, (17, 9, 10), b)
        self.assertEqual(coverage([base, second, third, fourth], [12, 13]), 6)
        for last in (window(a, b, (16, 9, 10)), window(a, b, (17, 6, 10)),
                     window(a, b, (17, 9, 8)), window(b, a)):
            with self.assertRaises(ValueError):
                coverage([base, second, third, last], [12, 13])
        with self.assertRaises(ValueError):
            coverage([base, second, third, fourth, window(a, b)], [12, 13])
        # Every report below is locally consistent, even the relabelled
        # control pair with the exact same digest as the original pair.
        for invalid in (window(a, b, (14, 6, 7)), window(a, b, (15, 5, 7)),
                        window(a, b, (15, 6, 8)), window(a, (13, 2, 9)),
                        window((13, 1, 4), (12, 2, 3)), window(b, a), window(a)):
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                coverage([base, invalid], [12, 13])
        for change in (dict(requested=4), dict(refused=1), dict(compared=2), dict(complete_sha256="f" * 64)):
            with self.subTest(change=change), self.assertRaises(ValueError):
                coverage([base, ({**second[0], **change}, second[1])], [12, 13])
        for controls in ([], [12, 12], [True], [12, 14]):
            with self.assertRaises(ValueError):
                coverage([base, second], controls)

    @staticmethod
    def _compiler_fixture():
        broad, _, paths = _fixture()
        for target in broad["targets"]:
            target["ruleClassId"] = 1
        broad["ruleClasses"] = [{"id": 1, "name": "rust_library"}]
        words = [paths[0], "--output-file", paths[5], "--", paths[2], paths[4],
                 "--sysroot=bazel-out/tool/bin/sysroot", "--emit=link=" + paths[5],
                 "--out-dir=bazel-out/target/bin", "--edition=2024"]
        return broad, words

    def _family_capture(self, broad, words, *, extra_words=None, narrow_source=5, narrow_ids=None,
                        narrow_inputs=None, split_after=None, query_batches=None, **options):
        from tools.v2_oracle import bootstrap_action_family_commands as family
        narrow = copy.deepcopy(broad)
        narrow["actions"] = [a for a in narrow["actions"] if a["mnemonic"] in ("Rustc", "RustcMetadata")]
        narrow["actions"][0]["arguments"] = ["rustc"]
        for action in narrow["actions"][1:]:
            primary = action["primaryOutputId"]
            peer = extra_words.get(primary) if isinstance(extra_words, dict) else extra_words
            action["arguments"] = words if primary == 6 else peer
        # The narrow graph can assign different IDs to the same inputs.
        remap = {3: 30, **(narrow_ids or {})}
        for artifact in narrow["artifacts"]:
            artifact["id"] = remap.get(artifact["id"], artifact["id"])
        for action in narrow["actions"]:
            action["primaryOutputId"] = remap.get(action["primaryOutputId"], action["primaryOutputId"])
            action["outputIds"] = [remap.get(i, i) for i in action["outputIds"]]
        if narrow_inputs is not None:
            narrow["depSetOfFiles"][0]["directArtifactIds"] = narrow_inputs
        remap[5] = narrow_source
        for depset in narrow["depSetOfFiles"]:
            depset["directArtifactIds"] = [remap.get(i, i) for i in depset["directArtifactIds"]]
        root = Path("/virtual-held-release")
        base = root / "bazel"
        raw = _encode(broad)
        api = {"read_file": lambda path, cap: raw, "EDGE_CONFIGURATION_FLAGS": ["--keep_going"],
               "MAX_EDGE_GRAPH_BYTES": graph.CAPTURE_BYTES, "TARGET": "//pkg:root"}
        stats = []
        options.setdefault("max_wire", family.MAX_SIDECAR)
        actions = narrow["actions"]
        batches = iter([actions] if split_after is None else [actions[:split_after], actions[split_after:]])
        if query_batches is not None:
            batches = ([actions[i] for i in indices] for indices in query_batches)

        def capture_batch(*args, **kwargs):
            return _encode({**narrow, "actions": next(batches)})

        report = json.loads(family.capture_rustc(
            root, base, capture_batch, [f"--output_base={base}"],
            ["--keep_going"], root / "release-edges.json", hashlib.sha256(raw).hexdigest(),
            api, observe_capture=stats.append, **options))
        return report, stats[0]

    def _compiler_capture(self, broad, words):
        report, stats = self._family_capture(broad, words)
        self.assertEqual(report["all"], [[1, "Rustc"], [6, "Rustc"]])
        self.assertEqual([row[0] for row in report["actions"]], [1, 6])
        return report["actions"][1], stats

    def test_family_window_skips_only_whole_owners_and_keeps_the_original_roster(self):
        from tools.v2_oracle import bootstrap_action_family_commands as family

        broad, words, peers = self._multi_fixture(extra=7)
        broad["targets"].append({"id": 5, "label": "@@zzz+//pkg:end", "ruleClassId": 1})
        for action in broad["actions"][-2:]:
            action["targetId"] = 5
        for i in range(201, 208):
            peers[i] = peers[7]
            broad["depSetOfFiles"][0]["directArtifactIds"].remove(i)
        control, skipped, tail = range(5), range(5, 10), (11, 10)

        def capture(batches, window=None, **options):
            return self._family_capture(broad, words, extra_words=peers, query_batches=batches,
                                        ordered_words=True, prior_prefix_count=5, cohort_window=window, **options)

        with patch.object(family, "MAX_RUSTC_COHORT_ROWS", 5):
            full, _ = capture([control, skipped, tail])
            with patch.object(family, "rustc_cohort_query", wraps=family.rustc_cohort_query) as query:
                window, stats = capture([control, tail], (2, 3))
                self.assertEqual([{key[1] for key in call.args[0]} for call in query.call_args_list],
                                 [{target["label"] for target in broad["targets"][:2]}, {"@@zzz+//pkg:end"}])
            self.assertEqual(stats["query_attempts"], 2)
            self.assertEqual(stats["attempted"], 7)
            self.assertEqual(window["prior_prefix"], [1, 6, 7, 9, 10])
            self.assertEqual(len(window["all"]), 12)
            self.assertEqual([r[0] for r in window["ordered"]][-2:], [206, 207])
            self.assertEqual(window, {**full, "cohorts": full["cohorts"][::2],
                                      **{key: [r for r in full[key] if r[0] not in range(201, 206)]
                                         for key in ("actions", "ordered")}})
            # A response for the skipped owner cannot fill the selected slot.
            wrong, _ = capture([control, skipped], (2, 3))
            self.assertEqual(wrong["cohorts"][-1], [2, 0, "cohort_refused"])
            self.assertEqual([r[0] for r in wrong["actions"]], window["prior_prefix"])
            # A refused prefix cannot be replaced by the tail or enable a query for it.
            failed, stats = capture([skipped], (2, 3))
            self.assertIsNone(failed["prior_prefix"])
            self.assertEqual(failed["actions"], [])
            self.assertEqual((stats["query_attempts"], stats["stop"]), (1, "prefix_refused"))

    def test_family_window_rejects_partial_overlapping_and_invalid_ranges_before_query(self):
        from tools.v2_oracle import bootstrap_action_family_commands as family

        broad, words, peers = self._multi_fixture(extra=1)
        with patch.object(family, "MAX_RUSTC_COHORT_ROWS", 5), patch.object(family, "rustc_cohort_query") as query:
            for pair in ([1, 2], (), (1,), (1, 2, 3), (True, 2), (1, 2.0), (0, 1), (-1, 2),
                         (1, 1), (2, 1), (1, 3), (1, graph.ACTION_LIMIT + 1)):
                with self.subTest(pair=pair), self.assertRaisesRegex(family.RustcFamilyCaptureRefusal, "scope"):
                    self._family_capture(broad, words, extra_words=peers, prior_prefix_count=5,
                                         ordered_words=True, cohort_window=pair)
            for count, ordered in ((None, True), (5, False), (4, True), (6, True)):
                with self.subTest(count=count), self.assertRaisesRegex(family.RustcFamilyCaptureRefusal, "scope"):
                    self._family_capture(broad, words, prior_prefix_count=count, ordered_words=ordered,
                                         cohort_window=(1, 2))
            for flag, window in ((True, None), (1, (1, 2)), (None, (1, 2))):
                with self.subTest(flag=flag), self.assertRaisesRegex(family.RustcFamilyCaptureRefusal, "scope"):
                    self._family_capture(broad, words, prior_prefix_count=5, ordered_words=True,
                                         cohort_window=window, wide_search=flag)
            for long, wide in ((True, False), (1, True), (None, True)):
                with self.subTest(long=long), self.assertRaisesRegex(family.RustcFamilyCaptureRefusal, "scope"):
                    self._family_capture(broad, words, prior_prefix_count=5, ordered_words=True,
                                         cohort_window=(1, 2), wide_search=wide, long_args=long)
            query.assert_not_called()

    @staticmethod
    def _word_hashes(words):
        return "".join(hashlib.sha256(word.encode("utf-8")).hexdigest() for word in words)

    def test_family_ordered_words_bind_each_primary_and_preserve_legacy_cohort(self):
        broad, argv = self._compiler_fixture()
        # Replace the repeated Symlink with a second compilation, queried in
        # reverse primary order. Only the two non-role cfg values trade places.
        selected = broad["actions"][-1]
        broad["actions"][4:] = [{**selected, "primaryOutputId": 7, "outputIds": [7],
                                 "actionKey": "d" * 64}, selected]
        words = [argv[0], *argv[3:6], *argv[8:], "-L", "bazel-out/tool/bin/sysroot/lib",
                 argv[6], "--cfg", "linux", "--cfg", "région"]
        other = words.copy()
        other[10], other[12] = other[12], other[10]

        def capture(command=words, **options):
            return self._family_capture(broad, command, extra_words=other, **options)[0]

        legacy = capture()
        prior = capture(prior_prefix_count=3)
        self.assertEqual(legacy["version"], 1)
        self.assertNotIn("ordered", legacy)
        self.assertNotIn("prior_prefix", legacy)
        self.assertEqual(prior, {**legacy, "version": 2, "prior_prefix": [1, 6, 7]})
        options = {"prior_prefix_count": 3, "ordered_words": True}
        ordered, stats = self._family_capture(broad, words, extra_words=other, **options)
        offered, left, spent, failed = stats["work"]
        self.assertEqual(offered, 2_000_000)
        self.assertEqual(sum(spent.values()), offered - left)
        self.assertIsNone(failed)
        # Both eligible rows must fit at the exact legacy limit. A scan
        # charged to primary 7 used to displace the final row and its cohort.
        _, previous = self._family_capture(broad, words, extra_words=other, prior_prefix_count=3)
        self.assertEqual(stats["work"], previous["work"])
        with patch.object(graph, "RUST_WORK_LIMIT", offered - left):
            self.assertEqual(capture(prior_prefix_count=3), prior)
            self.assertEqual(capture(**options), ordered)
        self.assertEqual(ordered, {**prior, "version": 3, "ordered": [
            [6, self._word_hashes(words), [8, 4], None],
            [7, self._word_hashes(other), [8, 4], None],
        ]})
        # The exact wire fits. One byte less cannot produce a partial cohort.
        size = len(_encode(ordered))
        self.assertEqual(capture(max_wire=size, **options), ordered)
        limited = capture(max_wire=size - 1, **options)
        self.assertEqual(limited, {**ordered, "ordered": []})
        self.assertLess(len(_encode(limited)), size)
        # Primary 7 was processed first. An ineligible peer preserves that
        # offer, while a malformed command rolls the entire cohort back.
        mixed = capture(words + ["--extern=x=x.rlib"], **options)
        self.assertEqual(mixed["ordered"], ordered["ordered"][1:])
        self.assertEqual(mixed["prior_prefix"], [1, 6, 7])
        refused = capture(words + [None], **options)
        self.assertEqual(refused["cohorts"], [[3, 0, "cohort_refused"]])
        self.assertEqual(refused["actions"], [])
        self.assertEqual(refused["ordered"], [])
        self.assertIsNone(refused["prior_prefix"])

    def test_family_ordered_words_preserve_the_exact_legacy_wire_and_work_limits(self):
        broad, words = self._compiler_fixture()

        def capture(**options):
            return self._family_capture(broad, words, prior_prefix_count=2, **options)

        legacy, stats = capture()
        self.assertEqual(legacy["prior_prefix"], [1, 6])
        expected = {**legacy, "version": 3, "ordered": []}
        # V2 quotes a leading comma on both lists and reserves its prefix
        # while the wire still contains null. Match the exact admission bound.
        prefix = legacy["prior_prefix"]
        reserve = 11 * len(prefix) + 16
        cap = len(_encode(legacy)) + 2 + reserve - (len(_encode(prefix)) - len(b"null"))
        with self.subTest(bound="wire"):
            self.assertEqual(capture(max_wire=cap - 1)[0]["actions"], [])
            self.assertEqual(capture(max_wire=cap)[0], legacy)
            self.assertEqual(capture(max_wire=cap, ordered_words=True)[0], expected)
        # The last word consumes the final visit. Its ordered evidence
        # must already have been classified on that same walk.
        offered, left, _, _ = stats["work"]
        with self.subTest(bound="work"), patch.object(graph, "RUST_WORK_LIMIT", offered - left):
            self.assertEqual(capture()[0], legacy)
            actual, tight = capture(ordered_words=True)
            self.assertEqual(actual, {**expected, "ordered": [
                [6, self._word_hashes(words), [6, 4], None]]})
            self.assertEqual(tight["work"][:2], [offered - left, 0])
            self.assertIsNone(tight["work"][3])

    def test_family_ordered_words_exclude_metadata_without_losing_its_legacy_roles(self):
        broad, words = self._compiler_fixture()
        broad["actions"][-1]["mnemonic"] = "RustcMetadata"
        words[7] = "--emit=metadata=" + words[2]
        prior, _ = self._family_capture(broad, words, prior_prefix_count=2)
        self.assertEqual(prior["all"], [[1, "Rustc"], [6, "RustcMetadata"]])
        self.assertEqual([role[1] for role in prior["actions"][1][7]],
                         ["wrapper", "wrapper_output", "compiler", "emit_metadata", "primary_out_dir"])
        report, _ = self._family_capture(broad, words, prior_prefix_count=2, ordered_words=True)
        self.assertEqual(report, {**prior, "version": 3, "ordered": []})

    def test_family_ordered_words_require_joined_source_launch_and_single_marker(self):
        broad, words = self._compiler_fixture()
        options = {"prior_prefix_count": 2, "ordered_words": True}
        for invalid in ({"ordered_words": True}, {**options, "ordered_words": 1}):
            with self.assertRaises(ValueError):
                self._family_capture(broad, words, **invalid)

        def check(candidate, argv):
            report, _ = self._family_capture(candidate, argv, **options)
            self.assertEqual(report["ordered"], [])
            self.assertEqual([row[0] for row in report["actions"]], [1, 6])
            self.assertEqual(report["prior_prefix"], [1, 6])

        for position, word in ((0, "unknown-wrapper"), (4, "other-rustc"),
                               (5, "unknown.rs"), (5, "bazel-out/target/bin/args"),
                               (6, "--sysroot=other")):
            with self.subTest(position=position, word=word):
                check(broad, words[:position] + [word] + words[position + 1:])
        for extra in (["--extern=name=lib.rlib"], ["--extern", "name=lib.rlib"],
                      ["-Ldependency=dir"], ["-L=dependency=dir"], ["-L", "dependency=dir"], [words[6]]):
            with self.subTest(extra=extra):
                check(broad, words + extra)
        candidate = copy.deepcopy(broad)
        candidate["actions"][3]["mnemonic"] = "Symlink"
        check(candidate, words)
        candidate = copy.deepcopy(broad)
        candidate["artifacts"][4]["isTreeArtifact"] = True
        check(candidate, words)
        candidate = copy.deepcopy(broad)
        candidate["depSetOfFiles"][0]["directArtifactIds"].remove(5)
        check(candidate, words)
        # A malformed narrow membership invalidates the entire cohort.
        for raw in (True, 5.0, 999):
            with self.subTest(narrow_source=raw):
                report, stats = self._family_capture(broad, words, narrow_source=raw, **options)
                self.assertEqual(stats["last_refusal_stage"], "membership")
                self.assertEqual(report["cohorts"], [[2, 0, "cohort_refused"]])
                self.assertEqual(report["actions"], [])
                self.assertEqual(report["ordered"], [])
                self.assertIsNone(report["prior_prefix"])

    def test_family_ordered_words_bind_one_generated_env_operand(self):
        broad, words = self._compiler_fixture()
        broad["actions"][1]["mnemonic"] = "ExtractCargoTomlEnvVars"
        pair = ["--env-file", "bazel-out/target/bin/args"]
        words[3:3] = pair

        def check(candidate, argv, env=None):
            report, _ = self._family_capture(candidate, argv, ordered_words=True, prior_prefix_count=2)
            self.assertEqual(report["ordered"], [
                [6, self._word_hashes(argv), [argv.index(words[8]), 4], env]])

        check(broad, words, [4, 2])
        check(broad, words[:3] + pair + words[3:])
        check(broad, words[:4] + ["unknown.env"] + words[5:])
        for change in ({"mnemonic": "FileWrite"}, {"primaryOutputId": 2.0}, {"outputIds": [2, 8]},
                       {"aspectDescriptorIds": [1]}, {"unresolvedSymlinkTarget": "foreign"}):
            with self.subTest(change=change):
                candidate = copy.deepcopy(broad)
                candidate["actions"][1].update(change)
                if "outputIds" in change:
                    candidate["artifacts"].append({**candidate["artifacts"][1], "id": 8})
                check(candidate, words)
        candidate = copy.deepcopy(broad)
        candidate["artifacts"][1]["isTreeArtifact"] = True
        check(candidate, words)
        candidate = copy.deepcopy(broad)
        candidate["depSetOfFiles"][0]["directArtifactIds"].remove(2)
        check(candidate, words)

    def _extern_fixture(self):
        broad, argv = self._compiler_fixture()
        broad["actions"][1]["mnemonic"] = "ExtractCargoTomlEnvVars"
        fragments = broad["pathFragments"]
        lib = fragments[broad["artifacts"][6]["pathFragmentId"] - 1]
        lib["label"] = "liboriginal.rlib"
        fragments.append({**lib, "id": len(fragments) + 1, "label": "liboriginal.rmeta"})
        broad["artifacts"].append({"id": 8, "pathFragmentId": len(fragments)})
        sets = broad["depSetOfFiles"]
        sets.append({"id": 2, "directArtifactIds": list(sets[0]["directArtifactIds"])})
        sets[0]["directArtifactIds"].append(7)
        dep = {**broad["actions"][-1], "primaryOutputId": 7, "outputIds": [8, 7],
               "inputDepSetIds": [2], "actionKey": "d" * 64}
        broad["actions"][4:6] = [dep]
        peer = [argv[0], "--env-file", "bazel-out/target/bin/args", *argv[3:7], *argv[8:]]
        return broad, peer + ["--extern=_alias9=bazel-out/target/bin/liboriginal.rlib",
                              "-Ldependency=bazel-out/target/bin"], peer

    def test_family_single_extern_binds_primary_and_preserves_prior_rows_at_the_limits(self):
        broad, words, peer = self._extern_fixture()
        # The new offer precedes the old ordered row in the narrow graph.
        broad["actions"][4:] = reversed(broad["actions"][4:])

        def capture(extra=peer, **options):
            return self._family_capture(broad, words, extra_words=extra, prior_prefix_count=3,
                                        narrow_ids={2: 20, 7: 70, 8: 80}, **options)

        prior, previous = capture()
        report, stats = capture(ordered_words=True)
        old = [7, self._word_hashes(peer), [6, 4], [2, 2]]
        binding = {"env": [2, 2], "extern": [9, 7, "_alias9"]}
        self.assertEqual(prior["prior_prefix"], [1, 6, 7])
        self.assertEqual(stats["work"], previous["work"])
        self.assertEqual(report, {**prior, "version": 3, "ordered": [
            [6, self._word_hashes(words), [6, 4], binding], old]})
        size = len(_encode(report))
        offered, left, _, _ = previous["work"]
        with patch.object(graph, "RUST_WORK_LIMIT", offered - left):
            self.assertEqual(capture(ordered_words=True, max_wire=size)[0], report)
            self.assertEqual(capture(ordered_words=True, max_wire=size - 1)[0], {**report, "ordered": [old]})
        # An extern-only list needs no leading comma. A later malformed
        # command instead rolls the whole cohort back, including the offer.
        single = capture(["rustc"], ordered_words=True)[0]
        self.assertEqual(single["ordered"], report["ordered"][:1])
        self.assertEqual(capture(["rustc"], ordered_words=True, max_wire=len(_encode(single)))[0], single)
        refused = capture([None], ordered_words=True)[0]
        self.assertEqual(refused["cohorts"], [[3, 0, "cohort_refused"]])
        self.assertEqual(refused["ordered"], [])

    def test_family_single_extern_offers_are_atomic_after_cargo_expansion(self):
        broad, cargo = self._cargo_wrapper_fixture()
        fragments = broad["pathFragments"]
        leaf = fragments[broad["artifacts"][6]["pathFragmentId"] - 1]
        leaf["label"] = "libderive.so"
        fragments.append({**leaf, "id": len(fragments) + 1, "label": "other.rlib"})
        broad["artifacts"].append({"id": 13, "pathFragmentId": len(fragments)})
        broad["depSetOfFiles"].append({"id": 2, "directArtifactIds": [1, 2, 3, 5, 7]})
        first = broad["actions"][-1]
        first["inputDepSetIds"] = [2]
        broad["actions"].extend([
            {**first, "primaryOutputId": 13, "outputIds": [13], "actionKey": "e" * 64},
            {**first, "primaryOutputId": 7, "outputIds": [7], "inputDepSetIds": [1], "actionKey": "f" * 64},
        ])
        cargo[27] = "--emit=link=bazel-out/target/bin/libderive.so"
        argv = cargo[:3] + cargo[23:27] + ["--extern=derive=bazel-out/target/bin/libderive.so",
                                         "-Ldependency=bazel-out/target/bin"]

        def capture(**options):
            return self._family_capture(broad, argv, extra_words={7: cargo, 13: argv},
                                        prior_prefix_count=4, ordered_words=True, **options)[0]

        report = capture()
        self.assertEqual([row[0] for row in report["ordered"]], [6, 7, 13])
        for row in report["ordered"][::2]:
            self.assertEqual(row[3], {"env": [2, 2], "extern": [7, 7, "derive"]})
        old = report["ordered"][1]
        self.assertEqual(len(old[3]), 8)
        size = len(_encode(report))
        self.assertEqual(capture(max_wire=size), report)
        self.assertEqual(capture(max_wire=size - 1), {**report, "ordered": [old]})

    def test_family_single_extern_requires_exact_alias_adjacency_and_wrapper(self):
        broad, words, peer = self._extern_fixture()
        extern, directory = words[-2:]

        def capture(argv):
            report, _ = self._family_capture(broad, argv, extra_words=peer, prior_prefix_count=3, ordered_words=True)
            self.assertEqual(report["prior_prefix"], [1, 6, 7])
            return [row[3] for row in report["ordered"] if row[0] == 6]

        alias = "a" * 256
        self.assertEqual(capture(peer + [extern.replace("_alias9", alias), directory]),
                         [{"env": [2, 2], "extern": [9, 7, alias]}])
        for name in ("", "2bad", "bad-name", "é", alias + "x"):
            with self.subTest(name=name):
                self.assertEqual(capture(peer + [extern.replace("_alias9", name), directory]), [])
        for tail in ([directory, extern], [extern, "--test", directory], [extern, directory + "/other"],
                     [extern, directory, extern], [extern, directory, directory],
                     ["--extern", extern[9:], directory], [extern, "-L", directory[2:]],
                     [extern, "-L=" + directory[2:]], [extern, directory, "--extern", extern[9:]],
                     [extern, directory, "--arg-file", words[2]], [extern, directory, "--env-file=" + words[2]],
                     [extern, directory, "-L", directory[2:]]):
            with self.subTest(tail=tail):
                self.assertEqual(capture(peer + tail), [])
        for prefix in ([], words[1:3] * 2, [*words[1:3], "--arg-file", words[2]]):
            with self.subTest(prefix=prefix):
                self.assertEqual(capture([words[0], *prefix, *words[3:]]), [])
        self.assertEqual(capture(peer[:5] + [extern, directory] + peer[5:]), [])
        broad["depSetOfFiles"][0]["directArtifactIds"].append(6)
        self.assertEqual(capture(peer + [extern.replace("liboriginal.rlib", "cache.rlib"), directory]), [])

    def test_family_single_extern_requires_a_joined_regular_rustc_primary(self):
        broad, words, peer = self._extern_fixture()

        def capture(candidate, **options):
            return self._family_capture(candidate, words, extra_words=peer, ordered_words=True,
                                        prior_prefix_count=3, **options)

        for change in ("tree", "missing", "unowned", "cooutput", "RustcMetadata", "Symlink", "env"):
            with self.subTest(change=change):
                candidate = copy.deepcopy(broad)
                if change == "tree":
                    candidate["artifacts"][6]["isTreeArtifact"] = True
                elif change == "missing":
                    candidate["depSetOfFiles"][0]["directArtifactIds"].remove(7)
                elif change == "unowned":
                    del candidate["actions"][4]
                elif change == "cooutput":
                    candidate["actions"][4]["primaryOutputId"] = 8
                elif change == "env":
                    candidate["actions"][1]["mnemonic"] = "FileWrite"
                else:
                    candidate["actions"][4]["mnemonic"] = change
                report, _ = capture(candidate)
                self.assertIn(6, [row[0] for row in report["actions"]])
                self.assertNotIn(6, [row[0] for row in report["ordered"]])
        for narrow in ([1, 2, 3, 5], [1, 2, 3, 5, 8], [1, 2, 3, 5, 7.0]):
            with self.subTest(narrow=narrow):
                report, stats = capture(broad, narrow_inputs=narrow)
                self.assertEqual(stats["last_refusal_stage"], "membership")
                self.assertEqual(report["actions"], [])
                self.assertEqual(report["ordered"], [])
        broad["actions"][4]["primaryOutputId"] = 8
        broad["depSetOfFiles"][0]["directArtifactIds"][-1] = 8
        words[-2] = words[-2].replace(".rlib", ".rmeta")
        self.assertEqual([row[0] for row in capture(broad)[0]["ordered"]], [8])

    def _extern_tree_fixture(self, count=2):
        broad, words, peer = self._extern_fixture()
        fragments = broad["pathFragments"]
        lib = fragments[broad["artifacts"][6]["pathFragmentId"] - 1]
        lib["label"] = "libderive.so"
        words[-2] = "--extern=derive=bazel-out/target/bin/libderive.so"
        prefix = ["--subst", "pwd=${pwd}", "--subst", "exec_root=${exec_root}",
                  "--subst", "output_base=${output_base}"]
        # The primary directory need not be its producer's only output.
        fragments.append({**lib, "id": len(fragments) + 1, "label": "dep101.env"})
        broad["artifacts"].append({"id": 100, "pathFragmentId": len(fragments)})
        for tree in range(101, 101 + count):
            name = f"dep+{tree}.out_dir"
            fragments.append({**lib, "id": len(fragments) + 1, "label": name})
            broad["artifacts"].append({"id": tree, "pathFragmentId": len(fragments), "isTreeArtifact": True})
            broad["actions"].append({**broad["actions"][1], "mnemonic": "CargoBuildScriptRun",
                                     "primaryOutputId": tree, "outputIds": [100, tree] if tree == 101 else [tree]})
            broad["depSetOfFiles"][0]["directArtifactIds"].append(tree)
            path = "bazel-out/target/bin/" + name
            # Order comes from argv, not the input set or producer roster.
            prefix[6:6] = ["--subst", path + "=" + path]
        return broad, words[:3] + prefix + words[3:], peer

    def test_family_extern_trees_preserve_argv_order_broad_ids_and_prior_wire(self):
        broad, words, peer = self._extern_tree_fixture()
        # Exercise the prior 30 singleton offers plus one new no-env peer.
        fragments = broad["pathFragments"]
        extra = {7: peer}
        for primary in range(201, 231):
            fragments.append({**fragments[-1], "id": len(fragments) + 1, "label": f"lib{primary}.rlib"})
            broad["artifacts"].append({"id": primary, "pathFragmentId": len(fragments)})
            broad["actions"].append({**broad["actions"][5], "primaryOutputId": primary, "outputIds": [primary]})
            extra[primary] = words if primary < 230 else words[:1] + words[3:]

        def capture(**options):
            return self._family_capture(broad, words, extra_words=extra, prior_prefix_count=33,
                                        narrow_ids={2: 20, 7: 70, 101: 401, 102: 402}, **options)

        prior, previous = capture()
        report, stats = capture(ordered_words=True)
        old = {"env": [2, 2], "extern": [19, 7, "derive"]}
        binding = {**old, "trees": [[10, 102], [12, 101]]}
        bare = {"env": None, "extern": [17, 7, "derive"], "trees": [[8, 102], [10, 101]]}
        self.assertEqual(stats["work"], previous["work"])
        self.assertEqual(prior["prior_prefix"], [1, 6, 7, *range(201, 231)])

        def expected(role):
            rows = [[i, self._word_hashes(words), [16, 4], role] for i in (6, *range(201, 230))]
            rows.insert(1, [7, self._word_hashes(peer), [6, 4], [2, 2]])
            return {**prior, "version": 3, "ordered": rows}

        legacy = expected(old)
        full = expected(binding)
        full["ordered"].append([230, self._word_hashes(extra[230]), [14, 4], bare])
        self.assertEqual(report, full)
        offered, left, _, _ = previous["work"]
        size = len(_encode(report))
        with patch.object(graph, "RUST_WORK_LIMIT", offered - left):
            self.assertEqual(capture(ordered_words=True, max_wire=size)[0], report)
            for cap in (size - 1, len(_encode(legacy))):
                self.assertEqual(capture(ordered_words=True, max_wire=cap)[0], legacy)

    def test_refused_oversized_cohort_keeps_prior_tree_proofs(self):
        from tools.v2_oracle import bootstrap_action_family_commands as family

        broad, words, peer = self._extern_tree_fixture()
        broad["targets"].append({"id": 4, "label": "@@zz+//pkg:later", "ruleClassId": 1})
        for primary in (201, 202):
            fragments = broad["pathFragments"]
            fragments.append({**fragments[-1], "id": len(fragments) + 1, "label": f"lib{primary}.rlib"})
            broad["artifacts"].append({"id": primary, "pathFragmentId": len(fragments)})
            broad["actions"].append({**broad["actions"][5], "targetId": 4,
                                     "primaryOutputId": primary, "outputIds": [primary]})

        def capture(limit):
            # A large regular offer cannot be retained. Its peer then
            # invalidates that entire cohort before any rows commit.
            return self._family_capture(
                broad, words, split_after=3, prior_prefix_count=3, ordered_words=True, max_wire=limit,
                extra_words={7: peer, 201: peer + ["--cfg=large"] * 120, 202: [None]})[0]

        with patch.object(family, "MAX_RUSTC_COHORT_ROWS", 3):
            full = capture(family.MAX_SIDECAR)
            self.assertEqual(full["cohorts"][1], [2, 0, "cohort_refused"])
            self.assertEqual(full["ordered"][0][3]["trees"], [[10, 102], [12, 101]])
            self.assertEqual(capture(len(_encode(full))), full)

    def test_family_extern_without_env_requires_one_to_64_proved_trees(self):
        for count in (0, 1, 64, 65):
            with self.subTest(count=count):
                broad, words, _ = self._extern_tree_fixture(count)
                argv = words[:1] + words[3:]

                def capture(**options):
                    return self._family_capture(broad, argv, extra_words=["rustc"], prior_prefix_count=3,
                                                ordered_words=True, **options)[0]

                report = capture()
                self.assertEqual(report["prior_prefix"], [1, 6, 7])
                if count in (0, 65):
                    self.assertEqual(report["ordered"], [])
                    continue
                trees = [[8 + 2 * i, 100 + count - i] for i in range(count)]
                binding = {"env": None, "extern": [13 + 2 * count, 7, "derive"], "trees": trees}
                self.assertEqual(report["ordered"], [[6, self._word_hashes(argv), [10 + 2 * count, 4], binding]])
                size = len(_encode(report))
                self.assertEqual(capture(max_wire=size), report)
                self.assertEqual(capture(max_wire=size - 1), {**report, "ordered": []})

    def test_family_extern_trees_require_the_entire_prefix_and_each_declared_input(self):
        broad, words, _ = self._extern_tree_fixture()

        def capture(candidate, argv, **options):
            return self._family_capture(candidate, argv, extra_words=["rustc"], prior_prefix_count=3,
                                        ordered_words=True, **options)

        def unproved(candidate, argv=words):
            legacy = {"env": [2, 2], "extern": [19, 7, "derive"]}
            self.assertEqual(capture(candidate, argv)[0]["ordered"],
                             [[6, self._word_hashes(argv), [16, 4], legacy]])
            self.assertEqual(capture(candidate, argv[:1] + argv[3:])[0]["ordered"], [])

        first, second = (words[i].partition("=")[0] for i in (10, 12))
        for at, value in ((4, words[6]), (6, words[8]), (8, "output_base=other"),
                          (11, "--out-dir"), (12, words[10]), (12, second), (12, second + "=" + first),
                          (12, first + "=" + second), (12, words[12] + "=")):
            with self.subTest(position=at, value=value):
                unproved(broad, words[:at] + [value] + words[at + 1:])
        for change in ({"mnemonic": "Symlink"}, {"primaryOutputId": 100}, {"primaryOutputId": 101.0},
                       {"aspectDescriptorIds": [1]}, {"unresolvedSymlinkTarget": ""}):
            with self.subTest(producer=change):
                candidate = copy.deepcopy(broad)
                candidate["actions"][-2].update(change)
                unproved(candidate)
        for change in ("unowned", "missing", "regular"):
            with self.subTest(change=change):
                candidate = copy.deepcopy(broad)
                if change == "unowned":
                    del candidate["actions"][-2]
                elif change == "missing":
                    candidate["depSetOfFiles"][0]["directArtifactIds"].remove(101)
                else:
                    candidate["artifacts"][-2]["isTreeArtifact"] = False
                unproved(candidate)
        for char in ("%", "=", "\\", "\n"):
            with self.subTest(char=char):
                candidate = copy.deepcopy(broad)
                candidate["pathFragments"][-2]["label"] += char
                unproved(candidate, words[:12] + [second + char + "=" + second + char] + words[13:])

        # Disagreement or a second ID at the same input path refuses the
        # underlying cohort, including any previously admitted ordered rows.
        inputs = broad["depSetOfFiles"][0]["directArtifactIds"]
        collision = copy.deepcopy(broad)
        collision["artifacts"][-1]["pathFragmentId"] = broad["artifacts"][-2]["pathFragmentId"]
        for candidate, narrow in ((broad, inputs[:-1]), (broad, inputs[:-1] + [102.0]), (collision, inputs)):
            report, stats = capture(candidate, words, narrow_inputs=narrow)
            self.assertEqual(stats["last_refusal_stage"], "membership")
            self.assertEqual(report["cohorts"], [[3, 0, "cohort_refused"]])
            self.assertEqual(report["ordered"], [])

    def _multi_fixture(self, trees=0, extra=0):
        broad, single, peer = self._extern_tree_fixture(trees)
        sets = broad["depSetOfFiles"]
        sets.append({"id": 3, "directArtifactIds": list(sets[0]["directArtifactIds"])})
        fragments = broad["pathFragments"]
        parent = fragments[broad["artifacts"][6]["pathFragmentId"] - 1]["parentId"]
        if extra:
            broad["targets"].append({"id": 4, "label": "@@zz+//pkg:later", "ruleClassId": 1})
        for primary in (9, 10, *range(201, 201 + extra)):
            fragments.append({"id": len(fragments) + 1, "parentId": parent, "label": f"d{primary}"})
            fragments.append({"id": len(fragments) + 1, "parentId": len(fragments), "label": "libdep.rlib"})
            broad["artifacts"].append({"id": primary, "pathFragmentId": len(fragments)})
            broad["actions"].append({**broad["actions"][4], "targetId": 4 if primary > 10 else 2,
                                     "primaryOutputId": primary, "outputIds": [primary],
                                     "inputDepSetIds": [3 if primary == 9 else 2]})
            sets[0]["directArtifactIds"].append(primary)
        # Direct IDs 10, 7. Search order 7, 9, 10 includes a transitive-only crate.
        extern, search = single[-2:]
        words = single[:-2] + ["--extern=alias=bazel-out/target/bin/d10/libdep.rlib", extern,
                               search, search + "/d9", search + "/d10"]
        return broad, words, {7: peer, 9: single, 10: ["rustc"]}

    def test_family_multi_keeps_alias_and_search_order_independent_of_input_ids(self):
        broad, words, peers = self._multi_fixture(2)

        def capture(**options):
            return self._family_capture(broad, words, extra_words=peers, prior_prefix_count=5,
                                        narrow_ids={7: 70, 9: 90, 10: 80, 101: 501, 102: 502}, **options)

        prior, previous = capture()
        report, stats = capture(ordered_words=True)
        trees = [[10, 102], [12, 101]]
        binding = {"env": [2, 2], "trees": trees, "externs": [[19, 10, "alias"], [20, 7, "derive"]],
                   "search": [[21, 7], [22, 9], [23, 10]]}
        old = [[7, self._word_hashes(peers[7]), [6, 4], [2, 2]],
               [9, self._word_hashes(peers[9]), [16, 4], {"env": [2, 2], "extern": [19, 7, "derive"], "trees": trees}]]
        self.assertEqual(prior["prior_prefix"], [1, 6, 7, 9, 10])
        self.assertEqual(stats["work"], previous["work"])
        self.assertEqual(report, {**prior, "version": 3, "ordered": [
            [6, self._word_hashes(words), [16, 4], binding], *old]})
        offered, left, _, _ = previous["work"]
        size = len(_encode(report))
        with patch.object(graph, "RUST_WORK_LIMIT", offered - left):
            self.assertEqual(capture(ordered_words=True, max_wire=size)[0], report)
            self.assertEqual(capture(ordered_words=True, max_wire=size - 1)[0], {**report, "ordered": old})

    def test_family_multi_is_atomic_across_cohorts_and_discards_refused_offers(self):
        from tools.v2_oracle import bootstrap_action_family_commands as family

        broad, words, peers = self._multi_fixture()
        broad["targets"].append({"id": 4, "label": "@@zz+//pkg:later", "ruleClassId": 1})
        broad["depSetOfFiles"].append({"id": 4, "directArtifactIds": [1, 3, 5, 7, 10]})
        fragments = broad["pathFragments"]
        for primary in (201, 202):
            fragments.append({**fragments[-1], "id": len(fragments) + 1, "label": f"lib{primary}.rlib"})
            broad["artifacts"].append({"id": primary, "pathFragmentId": len(fragments)})
            broad["actions"].append({**broad["actions"][5], "targetId": 4, "inputDepSetIds": [4],
                                     "primaryOutputId": primary, "outputIds": [primary]})
        # No env or trees, and one direct alias for two search directories.
        peers[201] = words[:1] + words[3:-5] + [words[-5], words[-1], words[-3]]
        # Reuse the same roots, but reverse the search words.
        peers[202] = peers[201][:-2] + peers[201][-2:][::-1]

        def capture(**options):
            return self._family_capture(broad, words, extra_words=peers, split_after=5, prior_prefix_count=5,
                                        ordered_words=True, **options)[0]

        with patch.object(family, "MAX_RUSTC_COHORT_ROWS", 5):
            full = capture()
            self.assertEqual([r[0] for r in full["ordered"]], [6, 7, 9, 201, 202])
            self.assertEqual(full["ordered"][-2][3], {"env": None, "trees": [], "externs": [[13, 10, "alias"]],
                                                      "search": [[14, 10], [15, 7]]})
            self.assertEqual(full["ordered"][-1][3]["search"], [[14, 7], [15, 10]])
            size = len(_encode(full))
            self.assertEqual(capture(max_wire=size), full)
            self.assertEqual(capture(max_wire=size - 1), {**full, "ordered": full["ordered"][1:3]})
            peers[201] += ["--cfg=large"] * 200
            peers[202] = [None]
            refused = capture()
            self.assertEqual(refused["cohorts"][-1], [2, 0, "cohort_refused"])
            self.assertEqual(refused["ordered"], full["ordered"][:3])
            self.assertEqual(capture(max_wire=len(_encode(refused))), refused)

    def test_family_multi_requires_exact_blocks_and_a_unique_primary_per_parent(self):
        broad, words, _ = self._multi_fixture()
        prefix = words[:-5]
        a, b, x, y, z = words[-5:]

        def capture(candidate, argv):
            report, _ = self._family_capture(candidate, argv, extra_words=["rustc"],
                                             ordered_words=True, prior_prefix_count=5)
            self.assertIn(6, [row[0] for row in report["actions"]])
            return [row[3] for row in report["ordered"]]

        for tail in ([a, b, x, z], [a, b, x, x, z], [a, b, x, y, z + "/other"],
                     [a.replace("/d10/", "/other/"), b, x, y, z],
                     [a, b, x, "--test", y, z], [a, "--test", b, x, y, z], [a, x, b, y, z],
                     [a, b.replace("derive", "alias"), x, y, z], [a, a.replace("alias", "other"), x, y, z],
                     [a, b.replace("derive", "2bad"), x, y, z], ["--extern", a[9:], b, x, y, z],
                     [a, b, x, "-L", y[2:], z], [a, b, x, y, z, "-L=" + z[2:]]):
            with self.subTest(tail=tail):
                self.assertEqual(capture(broad, prefix + tail), [])
        for argv in (words[:3] + ["--arg-file", words[2]] + words[3:], words[:4] + ["pwd=other"] + words[5:]):
            self.assertEqual(capture(broad, argv), [])
        for change in ("metadata", "cooutput", "tree", "same_parent", "missing"):
            with self.subTest(change=change):
                candidate = copy.deepcopy(broad)
                inputs = candidate["depSetOfFiles"][0]["directArtifactIds"]
                if change == "metadata":
                    candidate["actions"][-2]["mnemonic"] = "RustcMetadata"
                elif change == "cooutput":
                    inputs.append(8)
                elif change == "tree":
                    candidate["artifacts"][-2]["isTreeArtifact"] = True
                elif change == "same_parent":
                    candidate["pathFragments"][-3]["parentId"] = candidate["pathFragments"][-4]["parentId"]
                else:
                    inputs.remove(9)
                self.assertEqual(capture(candidate, prefix + [a, b, x, z] if change == "same_parent" else words), [])
        # Keeping just the two actual direct inputs allows equal-sized blocks.
        broad["depSetOfFiles"][0]["directArtifactIds"].remove(9)
        self.assertEqual(capture(broad, prefix + [a, b, x, z]), [{
            "env": [2, 2], "trees": [], "externs": [[15, 10, "alias"], [16, 7, "derive"]],
            "search": [[17, 7], [18, 10]]}])

    def test_family_multi_search_bound_never_truncates_the_declared_roster(self):
        for count in (64, 65):
            broad, words, _ = self._multi_fixture(extra=count - 3)
            words += [words[-3] + f"/d{i}" for i in range(201, 201 + count - 3)]

            def capture(argv):
                report, _ = self._family_capture(broad, argv, extra_words=["rustc"], split_after=5,
                                                 prior_prefix_count=5, ordered_words=True)
                self.assertEqual(len(report["actions"]), count + 2)
                return report["ordered"]

            if count == 64:
                self.assertEqual(len(capture(words)[0][3]["search"]), 64)
            else:
                self.assertEqual(capture(words), [])
                self.assertEqual(capture(words[:-1]), [])  # 65 declared, 64 rendered

    def _arg_file_fixture(self, trees=3, extra=0, suffix=".linksearchpaths"):
        broad, multi, peers = self._multi_fixture(trees, extra)
        # Cargo output 100 belongs to tree 101, last in substitution order.
        leaf = next(a["pathFragmentId"] for a in broad["artifacts"] if a["id"] == 100)
        name = "dep+101" + suffix
        broad["pathFragments"][leaf - 1]["label"] = name
        for root in (0, 2):
            broad["depSetOfFiles"][root]["directArtifactIds"].append(100)
        arg = ["--arg-file", "bazel-out/target/bin/" + name]
        return broad, multi, peers, multi[:3] + arg + multi[3:], peers[9][:3] + arg + peers[9][3:]

    def test_family_arg_file_binds_both_link_forms_after_prior_layers_atomically(self):
        from tools.v2_oracle import bootstrap_action_family_commands as family

        broad, multi, peers, arg_multi, arg_single = self._arg_file_fixture(extra=2)
        # Separate the two new offers across cohorts, each mixed with old rows.
        for action, root in zip(broad["actions"][-2:], (1, 3)):
            broad["depSetOfFiles"][0]["directArtifactIds"].remove(action["primaryOutputId"])
            action["inputDepSetIds"] = [root]
        peers[201], peers[202], peers[9] = arg_multi, peers[9], arg_single

        def capture(**options):
            return self._family_capture(broad, multi, extra_words=peers, split_after=5, prior_prefix_count=5,
                                        narrow_ids={2: 20, 7: 70, 9: 90, 10: 80, 100: 500, 101: 501}, **options)

        with patch.object(family, "MAX_RUSTC_COHORT_ROWS", 5):
            prior, previous = capture()
            full, stats = capture(ordered_words=True)
            self.assertEqual(stats["work"], previous["work"])
            self.assertEqual([r[0] for r in full["ordered"]], [6, 7, 9, 201, 202])
            wrapper = {"env": [2, 2], "arg": [4, 100], "trees": [[12, 103], [14, 102], [16, 101]]}
            links = {"externs": [[23, 10, "alias"], [24, 7, "derive"]], "search": [[25, 7], [26, 9], [27, 10]]}
            self.assertEqual(full["ordered"][2:4], [
                [9, self._word_hashes(arg_single), [20, 4], {**wrapper, "extern": [23, 7, "derive"]}],
                [201, self._word_hashes(arg_multi), [20, 4], {**wrapper, **links}],
            ])
            old = full["ordered"][:2] + full["ordered"][4:]
            self.assertIn("externs", old[0][3])
            self.assertIn("trees", old[2][3])
            offered, left, _, _ = previous["work"]
            size = len(_encode(full))
            with patch.object(graph, "RUST_WORK_LIMIT", offered - left):
                self.assertEqual(capture(ordered_words=True, max_wire=size)[0], full)
                self.assertEqual(capture(ordered_words=True, max_wire=size - 1)[0],
                                 {**prior, "version": 3, "ordered": old})
            peers[201] += ["--cfg=large"] * 200
            peers[202] = [None]
            refused = capture(ordered_words=True)[0]
            self.assertEqual(refused["cohorts"][-1], [2, 0, "cohort_refused"])
            self.assertEqual(refused["ordered"], full["ordered"][:3])
            self.assertEqual(capture(ordered_words=True, max_wire=len(_encode(refused)))[0], refused)

    def test_family_arg_file_requires_the_exact_cargo_cooutput_and_complete_prefix(self):
        def capture(broad, words, **options):
            report, _ = self._family_capture(broad, ["rustc"], extra_words={7: ["rustc"], 9: words, 10: ["rustc"]},
                                             prior_prefix_count=5, ordered_words=True, **options)
            self.assertEqual(len(report["actions"]), 5)
            return report

        broad, _, _, _, words = self._arg_file_fixture()
        for invalid in (words[:1] + words[3:], words[:3] + words[3:5] + words[3:],
                        words[:1] + words[3:5] + words[1:3] + words[5:], words + words[3:5],
                        words[:6] + ["pwd=other"] + words[7:], words[:11] + words[17:],
                        words[:15] + words[17:], words[:13] + words[11:13] + words[15:]):
            with self.subTest(argv=invalid):
                self.assertEqual(capture(broad, invalid)["ordered"], [])
        candidate, _, _, _, argv = self._arg_file_fixture(suffix=".flags")
        self.assertEqual(capture(candidate, argv)["ordered"], [])
        for change in ("missing", "tree", "extra_rustc", "foreign", "aspect", "symlink", "env"):
            candidate = copy.deepcopy(broad)
            inputs = candidate["depSetOfFiles"][2]["directArtifactIds"]
            script = next(a for a in candidate["actions"] if a["primaryOutputId"] == 101)
            if change == "missing":
                inputs.remove(100)
            elif change == "tree":
                next(a for a in candidate["artifacts"] if a["id"] == 100)["isTreeArtifact"] = True
            elif change == "extra_rustc":
                inputs.append(10)
            elif change == "foreign":
                script["outputIds"].remove(100)
                candidate["actions"].append({**script, "primaryOutputId": 100, "outputIds": [100]})
            elif change == "aspect":
                script["aspectDescriptorIds"] = [1]
            elif change == "symlink":
                script["unresolvedSymlinkTarget"] = ""
            elif change == "env":
                candidate["actions"][1]["mnemonic"] = "FileWrite"
            with self.subTest(change=change):
                self.assertEqual(capture(candidate, words)["ordered"], [])
        for count in (1, 64, 65):
            candidate, _, _, _, argv = self._arg_file_fixture(count)
            report = capture(candidate, argv)
            self.assertEqual([row[0] for row in report["ordered"]], [] if count == 65 else [9])
            if count <= 64:
                self.assertEqual(report["ordered"][0][3]["trees"][-1], [10 + 2 * count, 101])
                self.assertEqual(capture(candidate, argv, max_wire=len(_encode(report))), report)

    def _link_args_fixture(self, trees=4, extra=0, args=2):
        broad, _, peers, multi, single = self._arg_file_fixture(trees, extra)
        # The File order starts with odd-numbered producers, independently
        # of the descending substitution order. File 100 already uses 101.
        self.assertTrue(2 <= args <= trees)
        scripts = {a["primaryOutputId"]: a for a in broad["actions"]}
        order = [*range(103, 101 + trees, 2), *range(102, 101 + trees, 2)]
        leaf = next(a["pathFragmentId"] for a in broad["artifacts"] if a["id"] == 100)
        fragments = broad["pathFragments"]
        flags = []
        for i, tree in enumerate(order[:args - 1]):
            artifact = 99 - i
            scripts[tree]["outputIds"] = [tree, artifact]
            name = f"dep+{tree}.linksearchpaths"
            fragments.append({**fragments[leaf - 1], "id": len(fragments) + 1, "label": name})
            broad["artifacts"].append({"id": artifact, "pathFragmentId": len(fragments)})
            for root in (0, 2):
                broad["depSetOfFiles"][root]["directArtifactIds"].append(artifact)
            flags.extend(["--arg-file", "bazel-out/target/bin/" + name])
        return broad, multi, peers, multi[:5] + flags + multi[5:], single[:1] + single[3:5] + flags + single[5:]

    def _check_next_arg_tier(self, trees, args):
        from tools.v2_oracle import bootstrap_action_family_commands as family

        broad, _, peers, multi, single = self._link_args_fixture(trees=trees, extra=2, args=args)
        last_flag = 3 + 2 * (args - 1)
        prior_multi = multi[:last_flag] + multi[last_flag + 2:]
        for action, root in zip(broad["actions"][-2:], (1, 3)):
            broad["depSetOfFiles"][0]["directArtifactIds"].remove(action["primaryOutputId"])
            action["inputDepSetIds"] = [root]
        peers[201], peers[202], peers[9] = multi, peers[9], single

        def capture(**options):
            return self._family_capture(broad, prior_multi, extra_words=peers, split_after=5, prior_prefix_count=5,
                                        narrow_ids={2: 20, 98: 600, 99: 800, 100: 700, 101: 901, 103: 903, 105: 905}, **options)

        with patch.object(family, "MAX_RUSTC_COHORT_ROWS", 5):
            prior, previous = capture()
            full, stats = capture(ordered_words=True)
            self.assertEqual(stats["work"], previous["work"])
            self.assertEqual([r[0] for r in full["ordered"]], [6, 7, 9, 201, 202])
            old = {**prior, "version": 3, "ordered": full["ordered"][:2] + full["ordered"][4:]}
            offered, left, _, _ = previous["work"]
            size = len(_encode(full))
            with patch.object(graph, "RUST_WORK_LIMIT", offered - left):
                self.assertEqual(capture(ordered_words=True, max_wire=size)[0], full)
                self.assertEqual(capture(ordered_words=True, max_wire=size - 1)[0], old)
                self.assertEqual(capture(ordered_words=True, max_wire=len(_encode(old)))[0], old)
            peers[202] = [None]
            refused = capture(ordered_words=True)[0]
            self.assertEqual(refused["cohorts"][-1], [2, 0, "cohort_refused"])
            self.assertEqual(refused["ordered"], full["ordered"][:3])
            return full["ordered"], single, multi

    def test_family_two_arg_files_are_ordered_and_atomic_after_one_arg(self):
        ordered, single, multi = self._check_next_arg_tier(trees=4, args=2)
        self.assertEqual(ordered[0][3]["arg"], [4, 100])
        self.assertEqual(ordered[2:4], [
            [9, self._word_hashes(single), [22, 4], {
                "env": None, "args": [[2, 100], [4, 99]], "trees": [[12, 104], [14, 103], [16, 102], [18, 101]],
                "extern": [25, 7, "derive"]}],
            [201, self._word_hashes(multi), [24, 4], {
                "env": [2, 2], "args": [[4, 100], [6, 99]], "trees": [[14, 104], [16, 103], [18, 102], [20, 101]],
                "externs": [[27, 10, "alias"], [28, 7, "derive"]], "search": [[29, 7], [30, 9], [31, 10]]}],
        ])

    @staticmethod
    def _standalone_proc_macro(base, edition="2021"):
        return [*base[:12], "--crate-name=indoc", "--crate-type=proc-macro", "--edition=" + edition,
                "--extern", "proc_macro", *base[12:14]]

    def test_family_standalone_proc_macro_is_atomic_after_prior_orders(self):
        from tools.v2_oracle import bootstrap_action_family_commands as family

        broad, multi, peers = self._multi_fixture(extra=2)
        for action in broad["actions"][-2:]:
            broad["depSetOfFiles"][0]["directArtifactIds"].remove(action["primaryOutputId"])
        peers[9] = self._standalone_proc_macro(multi)
        peers[201] = self._standalone_proc_macro(multi, "2018")
        peers[202] = peers[7]

        def capture(**options):
            return self._family_capture(broad, multi, extra_words=peers, split_after=5, prior_prefix_count=5,
                                        narrow_ids={2: 20}, **options)

        with patch.object(family, "MAX_RUSTC_COHORT_ROWS", 5):
            prior, previous = capture()
            full, stats = capture(ordered_words=True)
            self.assertEqual(stats["work"], previous["work"])
            self.assertEqual([r[0] for r in full["ordered"]], [6, 7, 9, 201, 202])
            self.assertEqual(full["ordered"][2:4], [
                [i, self._word_hashes(peers[i]), [17, 4], [2, 2]] for i in (9, 201)])
            self.assertEqual(full, {**prior, "version": 3, "ordered": full["ordered"]})
            old = {**full, "ordered": full["ordered"][:2] + full["ordered"][4:]}
            size = len(_encode(full))
            offered, left, _, _ = previous["work"]
            with patch.object(graph, "RUST_WORK_LIMIT", offered - left):
                for cap in (size + 1, size, size - 1, len(_encode(old))):
                    self.assertEqual(capture(ordered_words=True, max_wire=cap)[0], full if cap >= size else old)
            peers[202] = [None]
            refused, _ = capture(ordered_words=True)
            self.assertEqual(refused["cohorts"][-1], [2, 0, "cohort_refused"])
            self.assertEqual(refused["ordered"], full["ordered"][:3])

    def test_family_standalone_proc_macro_requires_exact_prefix_and_literal_position(self):
        broad, base, _ = self._extern_tree_fixture(0)
        words = self._standalone_proc_macro(base, "2024")

        def capture(argv):
            report, _ = self._family_capture(broad, argv, extra_words=["rustc"], prior_prefix_count=3,
                                             ordered_words=True)
            self.assertEqual(len(report["actions"]), 3)
            return report["ordered"]

        self.assertEqual(capture(words), [[6, self._word_hashes(words), [17, 4], [2, 2]]])
        for at, value in ((2, words[11]), (4, "pwd=other"), (11, words[2]), (11, "missing.rs"),
                          (13, "--crate-type=rlib"), (14, "--edition=2015"), (14, "--edition=20210"),
                          (16, "proc_macro=foreign"), (16, "proc_macro2")):
            with self.subTest(at=at, value=value):
                self.assertEqual(capture(words[:at] + [value] + words[at + 1:]), [])
        pair = words[15:17]
        for invalid in (
                words[:1] + words[3:], words[:3] + ["--arg-file", words[2]] + words[3:],
                words[:9] + ["--subst", "other=other"] + words[9:],
                words[:13] + words[14:], words[:14] + words[15:],
                words[:13] + pair + words[13:15] + words[17:],
                words[:15] + words[17:] + pair, words[:17] + ["--cfg=gap"] + words[17:],
                words[:15] + base[-2:] + words[15:], words + base[-2:],
                words + pair, words + ["--edition=2018"], words + ["--crate-type=proc-macro"],
                words + ["--crate-type", "rlib"], words + ["--edition", "2015"],
                words + ["--arg-file", words[2]], words + ["--env-file", words[2]],
                words + ["--subst", "other=other"], words + ["--out-dir", "other"]):
            with self.subTest(argv=invalid):
                self.assertEqual(capture(invalid), [])
        broad["actions"][1]["mnemonic"] = "FileWrite"
        self.assertEqual(capture(words), [])

    @staticmethod
    def _cargo_proc_macro(base, edition="2018"):
        return [*base[:26], "--crate-name=paste", "--crate-type=proc-macro", "--edition=" + edition,
                "--extern", "proc_macro", *base[26:28]]

    def test_family_cargo_proc_macro_is_last_and_only_after_the_window_control(self):
        from tools.v2_oracle import bootstrap_action_family_commands as family

        broad, _, single, cargo = self._cargo_extern_fixture(dependencies=0, extra=2)
        for action in broad["actions"][-2:]:
            broad["depSetOfFiles"][0]["directArtifactIds"].remove(action["primaryOutputId"])
            action["inputDepSetIds"] = [3]
        earlier = self._standalone_proc_macro(cargo[:3] + cargo[11:17] + cargo[23:])
        peers = {7: earlier, 9: single, 10: ["rustc"], 201: self._cargo_proc_macro(cargo),
                 202: self._cargo_proc_macro(cargo, "2024")}

        def capture(first=cargo, window=(1, 2), **options):
            return self._family_capture(broad, first, extra_words=peers, split_after=5, prior_prefix_count=5,
                                        narrow_ids={2: 20, 99: 700, 100: 800, 101: 901},
                                        ordered_words=True, cohort_window=window, **options)

        with patch.object(family, "MAX_RUSTC_COHORT_ROWS", 5):
            old, previous = capture(window=None)
            self.assertEqual([r[0] for r in old["ordered"]], [6, 7, 9])
            self.assertEqual(old["prior_prefix"], [1, 6, 7, 9, 10])
            full, stats = capture()
            self.assertEqual(stats["work"], previous["work"])
            ids = [[2, 2], [4, 100], [6, 99], [8, 98], [10, 97], [18, 101], [20, 101], [22, 101]]
            self.assertEqual(full, {**old, "ordered": old["ordered"] + [
                [i, self._word_hashes(peers[i]), [31, 4], ids] for i in (201, 202)]})
            # Even an eligible paste-shaped prefix row remains a control.
            control, _ = capture(first=peers[201])
            self.assertEqual([r[0] for r in control["ordered"]], [7, 9, 201, 202])
            size = len(_encode(full))
            offered, left, _, _ = previous["work"]
            with patch.object(graph, "RUST_WORK_LIMIT", offered - left):
                for cap in (size + 1, size, size - 1, len(_encode(old))):
                    self.assertEqual(capture(max_wire=cap)[0], full if cap >= size else old)
            peers[202] = [None]
            refused, _ = capture()
            self.assertEqual(refused["cohorts"][-1], [2, 0, "cohort_refused"])
            self.assertEqual(refused["ordered"], old["ordered"])

    def test_family_cargo_proc_macro_requires_exact_wrapper_script_and_literal_pair(self):
        from tools.v2_oracle import bootstrap_action_family_commands as family

        broad, _, _, cargo = self._cargo_extern_fixture(dependencies=1, extra=1)
        broad["actions"][-1]["inputDepSetIds"] = [3]
        words = self._cargo_proc_macro(cargo, "2021")

        def capture(candidate, argv):
            peers = {7: ["rustc"], 9: ["rustc"], 10: ["rustc"], 201: argv}
            with patch.object(family, "MAX_RUSTC_COHORT_ROWS", 5):
                report, _ = self._family_capture(candidate, ["rustc"], extra_words=peers, split_after=5,
                                                 prior_prefix_count=5, ordered_words=True, cohort_window=(1, 2))
            self.assertEqual(len(report["actions"]), 6)
            return report["ordered"]

        self.assertEqual([row[0] for row in capture(broad, words)], [201])
        # The observed layout has unrelated rustc flags before and after
        # edition. Only the literal pair has to touch the sysroot word.
        longer = words[:28] + ["--cfg=first"] * 15 + words[28:29] + ["--cfg=next"] * 14 + words[29:]
        self.assertEqual(capture(broad, longer)[0][1:3], [self._word_hashes(longer), [60, 4]])
        for at, value in ((2, words[4]), (4, words[2]), (6, words[8]), (12, "pwd=bad"),
                          (20, words[18] + "=other"), (22, "other=" + words[18]),
                          (25, words[2]), (25, "missing.rs"), (26, "--crate-name="),
                          (27, "--crate-type=lib"), (28, "--edition=2015"), (30, "proc_macro=other")):
            with self.subTest(at=at, value=value):
                self.assertEqual(capture(broad, words[:at] + [value] + words[at + 1:]), [])
        for left, right in ((4, 6), (6, 8), (8, 10), (26, 27), (27, 28)):
            invalid = words.copy()
            invalid[left], invalid[right] = invalid[right], invalid[left]
            self.assertEqual(capture(broad, invalid), [])
        for invalid in (
                words[:5] + words[7:], words[:11] + words[5:7] + words[11:],
                words[:23] + words[21:23] + words[23:], words[:28] + words[29:],
                words[:31] + ["--cfg=gap"] + words[31:], words + words[29:31],
                words + ["--crate-name=other"], words + ["--edition=2021"], words + ["--crate-type=proc-macro"],
                words + ["--arg-file", words[6]], words + ["--env-file", words[2]],
                words + ["--extern=foreign=other.rlib", "-Ldependency=other"]):
            with self.subTest(argv=invalid):
                self.assertEqual(capture(broad, invalid), [])
        for at, artifact in ((4, 100), (6, 99), (8, 98), (10, 97)):
            renamed = copy.deepcopy(broad)
            leaf = next(a["pathFragmentId"] for a in renamed["artifacts"] if a["id"] == artifact)
            renamed["pathFragments"][leaf - 1]["label"] += ".other"
            self.assertEqual(capture(renamed, words[:at] + [words[at] + ".other"] + words[at + 1:]), [])
            foreign = copy.deepcopy(broad)
            scripts = {a["primaryOutputId"]: a for a in foreign["actions"]}
            scripts[101]["outputIds"].remove(artifact)
            scripts[102]["outputIds"].append(artifact)
            self.assertEqual(capture(foreign, words), [])

    def test_family_single_script_env_upgrades_only_window_suffix_after_all_prior_rows(self):
        from tools.v2_oracle import bootstrap_action_family_commands as family

        broad, _, single, cargo = self._cargo_extern_fixture(dependencies=0, extra=7)
        broad["targets"].append({"id": 5, "label": "@@zzz+//pkg:end", "ruleClassId": 1})
        for action in broad["actions"][-7:]:
            broad["depSetOfFiles"][0]["directArtifactIds"].remove(action["primaryOutputId"])
            action["inputDepSetIds"] = [3]
            if action["primaryOutputId"] >= 206:
                action["targetId"] = 5
        # rustc.bzl:850–854 appends the script env even if no other env was supplied.
        script = cargo[:1] + cargo[3:]
        macro = self._cargo_proc_macro(cargo)
        peers = {7: self._standalone_proc_macro(cargo[:3] + cargo[11:17] + cargo[23:]),
                 9: single, 10: ["rustc"], 201: script, 202: macro, 203: cargo,
                 204: ["rustc"], 205: ["rustc"], 206: script, 207: ["rustc"]}

        def capture(window=(1, 3), **options):
            return self._family_capture(
                broad, script, extra_words=peers, query_batches=[range(5), range(5, 10), (10, 11)],
                prior_prefix_count=5, ordered_words=True, cohort_window=window,
                narrow_ids={100: 800, 99: 700, 98: 600, 97: 500, 101: 901}, **options)

        with patch.object(family, "MAX_RUSTC_COHORT_ROWS", 5):
            default, previous = capture(window=None)
            self.assertEqual([r[0] for r in default["ordered"]], [6, 7, 9, 201, 203, 206])
            self.assertEqual([r[0] for r in default["ordered"] if r[3] is None], [6, 201, 206])
            old = copy.deepcopy(default)
            old["ordered"].insert(4, [202, self._word_hashes(macro), [31, 4], default["ordered"][4][3]])
            full, stats = capture()
            self.assertEqual(stats["work"], previous["work"])
            ids = [[2, 100], [4, 99], [6, 98], [8, 97], [16, 101], [18, 101], [20, 101]]
            expected = copy.deepcopy(old)
            for row in expected["ordered"]:
                if row[0] in (201, 206):
                    row[3] = ids
            self.assertEqual(full, expected)
            size = len(_encode(full))
            self.assertEqual(size - len(_encode(old)), 2 * (len(_encode(ids)) - len(b"null")))
            offered, left, _, _ = previous["work"]
            with patch.object(graph, "RUST_WORK_LIMIT", offered - left):
                for cap in (size + 1, size, size - 1, len(_encode(old)), len(_encode(default))):
                    want = full if cap >= size else old if cap >= len(_encode(old)) else default
                    self.assertEqual(capture(max_wire=cap)[0], want)
            # A later failed cohort cannot publish its pending upgrade.
            peers[207] = [None]
            refused, _ = capture()
            self.assertEqual(refused["cohorts"][-1], [2, 0, "cohort_refused"])
            self.assertEqual(refused["ordered"], full["ordered"][:-1])

    def test_family_single_script_env_preserves_unproved_and_already_bound_rows(self):
        from tools.v2_oracle import bootstrap_action_family_commands as family

        broad, _, _, cargo = self._cargo_extern_fixture(dependencies=1, extra=1)
        broad["actions"][-1]["inputDepSetIds"] = [3]
        words = cargo[:1] + cargo[3:]

        def capture(candidate, argv, window=(1, 2)):
            peers = {7: ["rustc"], 9: ["rustc"], 10: ["rustc"], 201: argv}
            with patch.object(family, "MAX_RUSTC_COHORT_ROWS", 5):
                report, _ = self._family_capture(candidate, ["rustc"], extra_words=peers, split_after=5,
                                                 prior_prefix_count=5, ordered_words=True, cohort_window=window)
            self.assertEqual(len(report["actions"]), 6)
            return report

        def unchanged(candidate, argv=words):
            prior = capture(candidate, argv, None)
            self.assertEqual([r[0] for r in prior["ordered"]], [201])
            self.assertEqual(capture(candidate, argv), prior)

        row, = capture(broad, words)["ordered"]
        self.assertEqual(row[3], [[2, 100], [4, 99], [6, 98], [8, 97], [16, 101], [18, 101], [20, 101]])
        extract = words[:2] + [cargo[2]] + words[3:]
        self.assertEqual(capture(broad, extract)["ordered"][0][3], [2, 2])
        unchanged(broad, extract)
        for at, value in ((2, words[4]), (4, words[6]), (6, words[8]), (8, words[4]),
                          (10, "pwd=bad"), (15, "--subst"), (16, words[2]),
                          (18, "wrong=" + words[16]), (20, words[16] + "=wrong")):
            with self.subTest(position=at):
                unchanged(broad, words[:at] + [value] + words[at + 1:])
        # All four Files still belong to the same script after a swap.
        # Producer equality alone cannot establish their argument roles.
        for left, right in ((2, 4), (4, 6), (6, 8)):
            invalid = words.copy()
            invalid[left], invalid[right] = invalid[right], invalid[left]
            unchanged(broad, invalid)
        for argv in (words[:7] + words[9:], words[:21] + words[19:21] + words[21:],
                     words + ["--arg-file", words[4]], words + ["--env-file", words[2]],
                     words + ["--subst", "wrong=other"]):
            unchanged(broad, argv)
        for artifact in (100, 99, 98, 97, 101):
            missing = copy.deepcopy(broad)
            missing["depSetOfFiles"][2]["directArtifactIds"].remove(artifact)
            unchanged(missing)
            wrong = copy.deepcopy(broad)
            next(a for a in wrong["artifacts"] if a["id"] == artifact)["isTreeArtifact"] = artifact != 101
            unchanged(wrong)
            if artifact != 101:
                foreign = copy.deepcopy(broad)
                scripts = {a["primaryOutputId"]: a for a in foreign["actions"]}
                scripts[101]["outputIds"].remove(artifact)
                scripts[102]["outputIds"].append(artifact)
                unchanged(foreign)
        for change in ({"mnemonic": "Symlink"}, {"primaryOutputId": 100}, {"aspectDescriptorIds": [1]},
                       {"unresolvedSymlinkTarget": ""}):
            candidate = copy.deepcopy(broad)
            next(a for a in candidate["actions"] if a["primaryOutputId"] == 101).update(change)
            unchanged(candidate)

    def test_family_two_arg_proc_macro_extern_is_an_exact_pair_after_search(self):
        broad, _, _, multi, single = self._link_args_fixture(trees=2)
        literal = ["--extern", "proc_macro"]
        kind = "--crate-type=proc-macro"

        for primary, base in [(6, multi), (9, single)]:
            def capture(argv):
                report, _ = self._family_capture(
                    broad, argv if primary == 6 else ["rustc"],
                    extra_words={7: ["rustc"], 9: argv if primary == 9 else ["rustc"], 10: ["rustc"]},
                    prior_prefix_count=5, ordered_words=True)
                self.assertEqual(len(report["actions"]), 5)
                return report["ordered"]

            at = base.index("--edition=2024")
            prefix, block = base[:at] + [kind], base[at + 1:]
            for edition in ("2018", "2021", "2024"):
                argv = prefix + ["--edition=" + edition] + block + literal
                row, = capture(argv)
                self.assertEqual(row[0:2], [primary, self._word_hashes(argv)])
                self.assertNotIn("proc_macro", str(row[3]))
            valid = prefix + ["--edition=2024"] + block
            for invalid in (
                base + literal, prefix + ["--edition=2015"] + block + literal,
                prefix + block + literal, valid + ["--extern"], valid + literal * 2,
                valid + ["--extern", "proc_macro=foreign"], valid + ["--extern", "other"],
                valid + ["--cfg=late"] + literal, valid[:-1] + literal + valid[-1:],
                valid + literal + ["--crate-type=rlib"], valid + literal + ["--edition=2015"],
            ):
                with self.subTest(primary=primary, argv=invalid):
                    self.assertEqual(capture(invalid), [])

    def test_family_two_arg_files_require_distinct_scripts_and_exact_prefix(self):
        def capture(candidate, argv):
            report, _ = self._family_capture(candidate, ["rustc"], extra_words={7: ["rustc"], 9: argv, 10: ["rustc"]},
                                             prior_prefix_count=5, ordered_words=True)
            self.assertEqual(len(report["actions"]), 5)
            return report["ordered"]

        broad, _, _, multi, words = self._link_args_fixture()
        for invalid in (words[:3] + words[1:3] + words[5:], words[:3] + words[5:7] + words[3:5] + words[7:],
                        words[:3] + words[5:] + words[3:5], words[:5] + words[3:], words[:13] + words[15:],
                        words[:11] + words[17:], words[:13] + words[11:13] + words[15:],
                        words[:1] + multi[1:3] * 2 + words[1:], words[:3] + multi[1:3] + words[3:]):
            with self.subTest(argv=invalid):
                self.assertEqual(capture(broad, invalid), [])
        for change in ("same_script", "missing", "directory", "suffix", "foreign", "aspect", "extra_rustc"):
            candidate = copy.deepcopy(broad)
            argv = words.copy()
            scripts = {a["primaryOutputId"]: a for a in candidate["actions"]}
            inputs = candidate["depSetOfFiles"][2]["directArtifactIds"]
            if change == "same_script":
                scripts[103]["outputIds"].remove(99)
                scripts[101]["outputIds"].append(99)
            elif change == "missing":
                inputs.remove(99)
            elif change == "directory":
                candidate["artifacts"][-1]["isTreeArtifact"] = True
            elif change == "suffix":
                argv[4] = argv[4].replace(".linksearchpaths", ".linkflags")
                candidate["pathFragments"][-1]["label"] = argv[4].rsplit("/", 1)[1]
            elif change == "foreign":
                scripts[103]["mnemonic"] = "FileWrite"
            elif change == "aspect":
                scripts[103]["aspectDescriptorIds"] = [1]
            else:
                inputs.append(10)
            with self.subTest(change=change):
                self.assertEqual(capture(candidate, argv), [])
        for count in (2, 64, 65):
            candidate, _, _, _, argv = self._link_args_fixture(count)
            ordered = capture(candidate, argv[:1] + argv[3:5] + argv[1:3] + argv[5:])
            if count == 65:
                self.assertEqual(ordered, [])
            else:
                self.assertEqual(len(ordered), 1)
                self.assertEqual(ordered[0][3]["args"], [[2, 99], [4, 100]])
                self.assertEqual(len(ordered[0][3]["trees"]), count)

    def test_family_many_args_preserve_two_arg_rows_and_roll_back_whole_tier(self):
        ordered, single, multi = self._check_next_arg_tier(trees=5, args=3)
        self.assertEqual(ordered[0][3]["args"], [[4, 100], [6, 99]])
        for row, words, first in zip(ordered[2:4], (single, multi), (2, 4)):
            self.assertEqual(row[1], self._word_hashes(words))
            self.assertEqual(row[3]["env"], None if first == 2 else [2, 2])
            self.assertEqual(row[3]["args"], [[first, 100], [first + 2, 99], [first + 4, 98]])
            self.assertEqual(row[3]["trees"], [[first + 12 + 2 * i, 105 - i] for i in range(5)])

    def test_family_many_args_bound_scripts_and_require_the_exact_proc_macro_pair(self):
        def capture(broad, words):
            report, _ = self._family_capture(broad, ["rustc"], extra_words={7: ["rustc"], 9: words, 10: ["rustc"]},
                                             prior_prefix_count=5, ordered_words=True)
            self.assertEqual(len(report["actions"]), 5)
            return report["ordered"]

        for count in (4, 5, 7, 32, 33):
            broad, _, _, _, words = self._link_args_fixture(trees=count, args=count)
            ordered = capture(broad, words)
            if count == 33:
                self.assertEqual(ordered, [])
            else:
                self.assertEqual(len(ordered), 1)
                self.assertEqual(ordered[0][3]["args"], [[2 + 2 * i, 100 - i] for i in range(count)])
        broad, _, _, _, words = self._link_args_fixture(trees=5, args=3)
        at = words.index("--edition=2024")
        literal = ["--extern", "proc_macro"]
        proc = words[:at] + ["--crate-type=proc-macro"] + words[at:]
        row, = capture(broad, proc + literal)
        self.assertEqual(row[1], self._word_hashes(proc + literal))
        self.assertEqual(row[3], capture(broad, proc)[0][3])
        for invalid in (words + literal, proc + literal * 2, proc + ["--cfg=late"] + literal,
                        proc + ["--extern", "other"], words[:5] + words[1:3] + words[7:],
                        words[:13] + words[15:], words[:7] + ["--out-dir", "local"] + words[7:]):
            with self.subTest(argv=invalid):
                self.assertEqual(capture(broad, invalid), [])
        # A different co-output from the first script cannot recur at the end.
        scripts = {a["primaryOutputId"]: a for a in broad["actions"]}
        scripts[105]["outputIds"].remove(98)
        scripts[101]["outputIds"].append(98)
        self.assertEqual(capture(broad, words), [])

    def _cargo_extern_fixture(self, dependencies=2, extra=0):
        broad, multi, peers = self._multi_fixture(dependencies + 1, extra)
        scripts = {a["primaryOutputId"]: a for a in broad["actions"]}
        fragments = broad["pathFragments"]
        leaf = next(a["pathFragmentId"] for a in broad["artifacts"] if a["id"] == 100)
        base = "bazel-out/target/bin/"
        for root in (0, 2):
            broad["depSetOfFiles"][root]["directArtifactIds"].append(100)

        def cooutput(tree, artifact, suffix):
            name = f"dep+{tree}.{suffix}"
            fragments.append({**fragments[leaf - 1], "id": len(fragments) + 1, "label": name})
            broad["artifacts"].append({"id": artifact, "pathFragmentId": len(fragments)})
            scripts[tree]["outputIds"].append(artifact)
            for root in (0, 2):
                broad["depSetOfFiles"][root]["directArtifactIds"].append(artifact)
            return ["--arg-file", base + name]

        # The dependency flags and substitutions have opposite orders.
        flags = []
        for i in range(dependencies):
            flags.extend(cooutput(102 + i, 96 - i, "linksearchpaths"))
        local = []
        for i, suffix in enumerate(("linksearchpaths", "flags", "linkflags")):
            local.extend(cooutput(101, 99 - i, suffix))
        directory = base + "dep+101.out_dir"
        start = multi[:3] + ["--env-file", base + "dep101.env"]
        end = local + multi[3:9] + ["--out-dir", directory]
        final = ["--subst", directory + "=" + directory]
        prefix = start + flags + end + multi[9:multi.index("--")] + final
        standalone = start + end + final * 2 + peers[7][3:]
        return broad, prefix + multi[multi.index("--"):], prefix + peers[9][peers[9].index("--"):], standalone

    def test_family_cargo_extern_tier_preserves_standalone_and_whole_cohorts(self):
        from tools.v2_oracle import bootstrap_action_family_commands as family

        broad, multi, single, standalone = self._cargo_extern_fixture(extra=2)
        for action, root in zip(broad["actions"][-2:], (1, 3)):
            broad["depSetOfFiles"][0]["directArtifactIds"].remove(action["primaryOutputId"])
            action["inputDepSetIds"] = [root]
        # Keep the earlier transitive-only form on a peer of the local group.
        transitive = multi[:3] + multi[5:11] + multi[15:21] + multi[23:29] + multi[31:]
        peers = {7: ["rustc"], 9: single, 10: ["rustc"], 201: multi, 202: standalone}

        def capture(**options):
            return self._family_capture(broad, transitive, extra_words=peers, split_after=5, prior_prefix_count=5,
                                        narrow_ids={2: 20, 95: 700, 98: 701, 100: 800, 101: 901, 103: 903}, **options)

        with patch.object(family, "MAX_RUSTC_COHORT_ROWS", 5):
            prior, previous = capture()
            full, stats = capture(ordered_words=True)
            self.assertEqual(stats["work"], previous["work"])
            self.assertEqual([r[0] for r in full["ordered"]], [6, 9, 201, 202])
            self.assertEqual(full["ordered"][0][3]["args"], [[4, 96], [6, 95], [8, 99]])
            self.assertEqual(full["ordered"][-1][3], [
                [2, 2], [4, 100], [6, 99], [8, 98], [10, 97], [18, 101], [20, 101], [22, 101]])
            cargo = [[2, 2], [4, 100], [6, 96], [8, 95], [10, 99], [12, 98], [14, 97],
                     [22, 101], [24, 103], [26, 102], [28, 101], [30, 101]]
            self.assertEqual(full["ordered"][1:3], [
                [9, self._word_hashes(single), [34, 4], {"cargo": cargo, "extern": [37, 7, "derive"]}],
                [201, self._word_hashes(multi), [34, 4], {"cargo": cargo,
                    "externs": [[37, 10, "alias"], [38, 7, "derive"]], "search": [[39, 7], [40, 9], [41, 10]]}],
            ])
            old = {**prior, "version": 3, "ordered": full["ordered"][::3]}
            size = len(_encode(full))
            offered, left, _, _ = previous["work"]
            with patch.object(graph, "RUST_WORK_LIMIT", offered - left):
                self.assertEqual(capture(ordered_words=True, max_wire=size)[0], full)
                self.assertEqual(capture(ordered_words=True, max_wire=size - 1)[0], old)
                self.assertEqual(capture(ordered_words=True, max_wire=len(_encode(old)))[0], old)
            peers[202] = [None]
            refused = capture(ordered_words=True)[0]
            self.assertEqual(refused["cohorts"][-1], [2, 0, "cohort_refused"])
            self.assertEqual(refused["ordered"], full["ordered"][:2])

    def test_family_cargo_extern_requires_the_complete_local_and_dependency_groups(self):
        def capture(candidate, words):
            report, _ = self._family_capture(candidate, ["rustc"], extra_words={7: ["rustc"], 9: words, 10: ["rustc"]},
                                             prior_prefix_count=5, ordered_words=True)
            self.assertEqual(len(report["actions"]), 5)
            return report["ordered"]

        for count in (0, 1, 4, 29, 30):
            candidate, _, words, _ = self._cargo_extern_fixture(count)
            rows = capture(candidate, words)
            if count == 30:
                self.assertEqual(rows, [])
            else:
                self.assertEqual(len(rows), 1)
                self.assertEqual(len(rows[0][3]["cargo"]), 8 + 2 * count)
        broad, _, words, _ = self._cargo_extern_fixture()
        # Move the repeated primary inside the transitive list.
        middle = words[:26] + [words[28], words[27], words[26]] + words[29:]
        row, = capture(broad, middle)
        self.assertEqual(row[3]["cargo"][-4:], [[24, 103], [26, 101], [28, 102], [30, 101]])
        for a, b in ((2, 4), (6, 10), (10, 12), (12, 14), (22, 24), (24, 30)):
            invalid = words.copy()
            invalid[a], invalid[b] = invalid[b], invalid[a]
            self.assertEqual(capture(broad, invalid), [])
        for index, value in ((3, "--arg-file"), (6, words[8]), (8, words[10]), (10, words[12]),
                             (16, "pwd=bad"), (21, "--subst"), (22, words[24].partition("=")[0]),
                             (26, words[24]), (28, words[26]), (30, words[24]), (30, words[22] + "=other")):
            with self.subTest(index=index):
                invalid = words[:index] + [value] + words[index + 1:]
                self.assertEqual(capture(broad, invalid), [])
        proc = words[:-2] + ["--crate-type=proc-macro"] + words[-2:] + ["--extern", "proc_macro"]
        for argv in (proc, words[:23] + words[25:], words[:29] + words[31:], words + ["--arg-file", words[6]],
                     words[:31] + words[29:31] + words[31:], words + ["--subst", words[30]]):
            self.assertEqual(capture(broad, argv), [])
        for change in ("extra_rustc", "missing", "tree", "local_env", "local_arg", "dependency", "symlink", "aspect"):
            candidate = copy.deepcopy(broad)
            scripts = {a["primaryOutputId"]: a for a in candidate["actions"]}
            inputs = candidate["depSetOfFiles"][2]["directArtifactIds"]
            if change == "extra_rustc":
                inputs.append(10)
            elif change == "missing":
                inputs.remove(97)
            elif change == "tree":
                next(a for a in candidate["artifacts"] if a["id"] == 101)["isTreeArtifact"] = False
            elif change in ("local_env", "local_arg", "dependency"):
                artifact = {"local_env": 100, "local_arg": 98, "dependency": 95}[change]
                scripts[103 if artifact == 95 else 101]["outputIds"].remove(artifact)
                scripts[102]["outputIds"].append(artifact)
            elif change == "symlink":
                scripts[101]["unresolvedSymlinkTarget"] = ""
            else:
                scripts[102]["aspectDescriptorIds"] = [1]
            with self.subTest(change=change):
                self.assertEqual(capture(candidate, words), [])

    def _window_link_fixture(self):
        broad, multi, single, standalone = self._cargo_extern_fixture(extra=7)
        broad["targets"].append({"id": 5, "label": "@@zzz+//pkg:end", "ruleClassId": 1})
        for action in broad["actions"][-7:]:
            primary = action["primaryOutputId"]
            broad["depSetOfFiles"][0]["directArtifactIds"].remove(primary)
            action["inputDepSetIds"] = [1 if primary in (204, 206) else 3]
            if primary >= 206:
                action["targetId"] = 5

        def macro(words):
            at = words.index("--") + 3
            return (words[:at] + ["--crate-name=demo", "--crate-type=proc-macro"]
                    + words[at:] + ["--extern", "proc_macro"])

        # The same bare singleton in the prefix and the suffix tests the window boundary.
        bare = single[:1] + single[15:21] + single[31:]
        one = single[:1] + single[5:7] + single[15:21] + single[25:27]
        peers = {7: ["rustc"], 9: bare, 10: ["rustc"], 201: bare, 202: one + single[31:],
                 203: single[:1] + single[3:5] + single[9:], 204: macro(multi[:7] + multi[9:]),
                 205: single, 206: macro(one + multi[31:]), 207: standalone[:1] + standalone[3:]}
        return broad, multi, peers

    def _window_links(self, broad, words, peers, *, window=(1, 3), **options):
        from tools.v2_oracle import bootstrap_action_family_commands as family
        with patch.object(family, "MAX_RUSTC_COHORT_ROWS", 5):
            return self._family_capture(
                broad, words, extra_words=peers, query_batches=[range(5), range(5, 10), (10, 11)],
                prior_prefix_count=5, ordered_words=True, cohort_window=window,
                narrow_ids={2: 20, 7: 70, 96: 700, 100: 800, 101: 901, 102: 902}, **options)

    def test_family_window_links_keep_full_roster_and_rollback_after_previous_tiers(self):
        broad, multi, peers = self._window_link_fixture()
        default, previous = self._window_links(broad, multi, peers, window=None)
        self.assertEqual([row[0] for row in default["ordered"]], [6, 205, 207])
        old = copy.deepcopy(default)
        old["ordered"][-1][3] = [[2, 100], [4, 99], [6, 98], [8, 97], [16, 101], [18, 101], [20, 101]]
        full, stats = self._window_links(broad, multi, peers)
        self.assertEqual(stats["work"], previous["work"])
        self.assertEqual([row[0] for row in full["ordered"]], [6, *range(201, 208)])
        rows = {row[0]: row for row in full["ordered"]}
        self.assertEqual([rows[i] for i in (6, 205, 207)], old["ordered"])
        for i in range(201, 208):
            self.assertEqual(rows[i][1], self._word_hashes(peers[i]))
        self.assertEqual(rows[201][3], {"env": None, "trees": [], "extern": [13, 7, "derive"]})
        arg = {"env": None, "trees": [[10, 102]], "arg": [2, 96]}
        self.assertEqual(rows[202][3], {**arg, "extern": [17, 7, "derive"]})
        self.assertEqual(rows[206][3], {**arg, "externs": [[19, 10, "alias"], [20, 7, "derive"]],
                                        "search": [[21, 7], [22, 9], [23, 10]]})
        self.assertEqual(rows[203][3], {"cargo": [[2, 100], [4, 99], [6, 98], [8, 97], [16, 101],
                                                       [18, 103], [20, 102], [22, 101], [24, 101]],
                                       "extern": [31, 7, "derive"]})
        self.assertEqual(rows[204][3]["cargo"], [[2, 2], [4, 100], [6, 96], [8, 99], [10, 98], [12, 97],
                                                [20, 101], [22, 103], [24, 102], [26, 101], [28, 101]])
        size = len(_encode(full))
        offered, left, _, _ = previous["work"]
        with patch.object(graph, "RUST_WORK_LIMIT", offered - left):
            for cap in (size + 1, size, size - 1, len(_encode(old)), len(_encode(default))):
                want = full if cap >= size else old if cap >= len(_encode(old)) else default
                self.assertEqual(self._window_links(broad, multi, peers, max_wire=cap)[0], want)
        peers[207] = [None]
        refused, _ = self._window_links(broad, multi, peers)
        self.assertEqual(refused["cohorts"][-1], [2, 0, "cohort_refused"])
        self.assertEqual(refused["ordered"], full["ordered"][:-2])

    def test_family_window_links_require_the_whole_roster_and_one_correlated_tree(self):
        broad, multi, peers = self._window_link_fixture()

        def offered(candidate, commands):
            result, _ = self._window_links(candidate, multi, commands)
            self.assertEqual(len(result["actions"]), 12)
            return {r[0] for r in result["ordered"]}

        # Even a bare 1/1 pair must account for every other Rustc input.
        extra = copy.deepcopy(broad)
        extra["depSetOfFiles"][2]["directArtifactIds"].append(10)
        self.assertTrue({201, 202, 203}.isdisjoint(offered(extra, peers)))
        bare, one = peers[201], peers[202]
        other_tree = multi[23:25]
        for index, argv in (
            (201, bare[:2] + ["pwd=other"] + bare[3:]),
            (201, bare + ["--subst", "extra=extra"]),
            (202, one[:9] + one[11:]),
            (202, one[:9] + other_tree + one[11:]),
            (202, one[:9] + other_tree + one[9:]),
            (202, one[:2] + [multi[8]] + one[3:]),
            (202, one + ["--arg-file", one[2]]),
        ):
            with self.subTest(primary=index, argv=argv):
                self.assertNotIn(index, offered(broad, {**peers, index: argv}))

    def test_family_window_cargo_binds_each_search_and_bounds_additional_trees(self):
        from tools.v2_oracle import bootstrap_action_family_commands as family

        def capture(candidate, argv):
            with patch.object(family, "MAX_RUSTC_COHORT_ROWS", 5):
                report, _ = self._family_capture(
                    candidate, ["rustc"], extra_words={7: ["rustc"], 9: ["rustc"], 10: ["rustc"], 201: argv},
                    prior_prefix_count=5, ordered_words=True, split_after=5, cohort_window=(1, 2))
            self.assertEqual(len(report["actions"]), 6)
            return report["ordered"]

        for count in (3, 29, 30):
            broad, _, single, _ = self._cargo_extern_fixture(count, extra=1)
            broad["actions"][-1]["inputDepSetIds"] = [3]
            script = single[:1] + single[3:]
            self.assertEqual(bool(capture(broad, script)), count <= 29)
            # Each dropped dependency argument leaves its distinct tree.
            for extra in (1, 2, 3):
                argv = script[:3] + script[3 + 2 * extra:]
                self.assertEqual(bool(capture(broad, argv)), extra <= 2)
            if count == 3:
                # Same cardinality, but the selected dependency's tree is absent.
                at = script.index("--out-dir") + 2
                invalid = script[:3] + script[5:at] + script[at + 2:]
                self.assertEqual(capture(broad, invalid), [])
                for i, value in ((2, single[2]), (4, script[6]), (6, script[10]),
                                 (at + 1, script[at + 3]), (script.index("--") - 1, script[at + 1])):
                    self.assertEqual(capture(broad, script[:i] + [value] + script[i + 1:]), [])
                extra_tree = script[:3] + script[5:]
                foreign = copy.deepcopy(broad)
                next(a for a in foreign["actions"] if a["primaryOutputId"] == 102)["aspectDescriptorIds"] = [1]
                self.assertEqual(capture(foreign, extra_tree), [])

    def test_family_window_links_require_the_exact_proc_macro_suffix(self):
        broad, multi, peers = self._window_link_fixture()
        for primary in (204, 206):
            argv = peers[primary]
            at = argv.index("--crate-type=proc-macro")
            edition = argv.index("--edition=2024")
            for invalid in (
                argv[:at] + argv[at + 1:], argv[:at] + ["--crate-type=rlib"] + argv[at + 1:],
                argv[:at] + argv[at:at + 2][::-1] + argv[at + 2:],
                argv[:edition] + ["--edition=2015"] + argv[edition + 1:], argv[:edition] + argv[edition + 1:],
                argv[:-2], argv[:-1], argv[:-1] + ["proc_macro=path"], argv + argv[-2:],
                argv[:-2] + ["--cfg=late"] + argv[-2:], argv[:-3] + argv[-2:] + argv[-3:-2],
                argv + ["--edition=2021"], argv + ["--crate-type=rlib"], argv + ["proc_macro"],
            ):
                with self.subTest(primary=primary, argv=invalid):
                    result, _ = self._window_links(broad, multi, {**peers, primary: invalid})
                    self.assertEqual(len(result["actions"]), 12)
                    self.assertNotIn(primary, [row[0] for row in result["ordered"]])

    def _wide_fixture(self, search=65, direct=1, trees=4, args=3):
        broad, multi, _, _ = self._cargo_extern_fixture(trees - 1, extra=search)
        # Keep the original five controls together and query one later owner.
        # The remaining library owners are inputs, outside the selected window.
        broad["targets"].append({"id": 5, "label": "@@ww+//pkg:wide", "ruleClassId": 1})
        for action in broad["actions"][-search:][:3]:
            broad["depSetOfFiles"][0]["directArtifactIds"].remove(action["primaryOutputId"])
            action.update(targetId=5, inputDepSetIds=[2 if action["primaryOutputId"] == 203 else 1])
        extra = range(204, 201 + search)
        aliases = [f"--extern=lib{i}=bazel-out/target/bin/d{i}/libdep.rlib"
                   for i in reversed(extra[:direct - 1])]
        launch = multi.index("--")
        tail = multi[launch:-5] + aliases + multi[-4:] + [multi[-3] + f"/d{i}" for i in extra]
        literals = multi.index("--subst")
        # Reuse the declared script outputs in two disjoint wrapper layouts.
        # The local tree appears last in the transitive list and once more
        # after it. The other three script outputs precede the literals.
        script = multi[:1] + multi[3:5] + multi[5:5 + 2 * (args - 3)] + multi[literals - 6:launch] + tail
        link = (multi[:3] + multi[5:5 + 2 * (args - 1)] + multi[literals - 6:literals - 4]
                + multi[literals:literals + 6] + multi[literals + 8:launch - 2] + tail)
        control = multi[:1] + tail[:4]
        return broad, link, {7: control, 9: ["rustc"], 10: ["rustc"], 201: link[:1] + link[3:],
                             202: script, 203: control}

    def _wide_capture(self, broad, link, peers, *, wide_search=True, **options):
        from tools.v2_oracle import bootstrap_action_family_commands as family

        with patch.object(family, "MAX_RUSTC_COHORT_ROWS", 5):
            return self._family_capture(
                broad, link, extra_words=peers, prior_prefix_count=5, ordered_words=True,
                query_batches=[range(5), range(5, 8)], cohort_window=(1, 2), wide_search=wide_search,
                narrow_ids={2: 700, 7: 701, 99: 702, 101: 703, 204: 704}, **options)

    def test_family_wide_preserves_controls_and_prices_two_atomic_tiers(self):
        fixture = self._wide_fixture(direct=3)
        prior, before = self._wide_capture(*fixture, wide_search=False)
        self.assertEqual([r[0] for r in prior["ordered"]], [7, 203])
        full, stats = self._wide_capture(*fixture)
        self.assertEqual(stats["work"], before["work"])
        self.assertEqual(len(full["actions"]), 8)
        self.assertEqual({**full, "ordered": prior["ordered"]}, prior)
        self.assertEqual([r[0] for r in full["ordered"]], [6, 7, 201, 202])
        link, control, other, cargo = full["ordered"]
        self.assertEqual(control, prior["ordered"][0])
        self.assertEqual(link[3]["env"], [2, 2])
        self.assertIsNone(other[3]["env"])
        self.assertEqual([item[1] for item in link[3]["externs"]], [205, 204, 7])
        self.assertEqual([item[1] for item in link[3]["search"]], [7, 9, 10, *range(204, 266)])
        self.assertEqual([item[1] for item in cargo[3]["cargo"]], [100, 99, 98, 97, 101, 104, 103, 102, 101, 101])
        links = {**full, "ordered": [link, control, other]}
        controls = {**full, "ordered": [control]}
        offered, left = stats["work"][:2]
        with patch.object(graph, "RUST_WORK_LIMIT", offered - left):
            for projection, short in ((full, links), (links, controls)):
                exact = len(_encode(projection))
                self.assertEqual(self._wide_capture(*fixture, max_wire=exact)[0], projection)
                self.assertEqual(self._wide_capture(*fixture, max_wire=exact - 1)[0], short)
        with patch.object(graph, "RUST_WORK_LIMIT", offered - left - 1):
            refused, stats = self._wide_capture(*fixture)
            self.assertEqual(refused["cohorts"][-1], [3, 0, "work_bound"])
            self.assertEqual(refused["ordered"], full["ordered"][:2])
            self.assertEqual(stats["work"][1], 0)
        broad, link, peers = fixture
        peers[203] = [None]
        refused = self._wide_capture(broad, link, peers)[0]
        self.assertEqual(refused["cohorts"][-1], [3, 0, "cohort_refused"])
        self.assertEqual(refused["ordered"], full["ordered"][:2])

    def test_family_wide_prices_later_links_before_any_prefix_local_cargo(self):
        broad, _, peers = self._wide_fixture(trees=36, args=32)
        # A local script offer arrives before both a control and a link.
        fixture = broad, peers[202], peers
        full, _ = self._wide_capture(*fixture)
        self.assertEqual([r[0] for r in full["ordered"]], [6, 7, 201, 202])
        self.assertEqual(len(full["ordered"][0][3]["cargo"]), 1 + 32 + 2 + 36)
        links = {**full, "ordered": full["ordered"][1:3]}
        self.assertEqual(self._wide_capture(*fixture, max_wire=len(_encode(full)) - 1)[0], links)
        self.assertEqual(self._wide_capture(*fixture, max_wire=len(_encode(links)))[0], links)

    def test_family_wide_link_preserves_only_the_pinned_proc_macro_pair(self):
        broad, link, peers = self._wide_fixture()
        kind = link.index("--") + 4
        body = link[:kind - 1] + ["--crate-name=derive", "--crate-type=proc-macro"] + link[kind - 1:]
        suffix = ["--extern", "proc_macro"]
        proc = body + suffix
        report, _ = self._wide_capture(broad, proc, peers)
        self.assertEqual(report["ordered"][0][0:2], [6, self._word_hashes(proc)])
        for invalid in (body, proc + suffix, body + ["--cfg=extra"] + suffix,
                        proc[:kind - 1] + proc[kind - 1:kind + 1][::-1] + proc[kind + 1:],
                        [word for word in proc if word != "--edition=2024"]):
            report, _ = self._wide_capture(broad, invalid, peers)
            self.assertEqual([row[0] for row in report["ordered"]], [7, 201, 202])

    def test_family_wide_bounds_never_relax_ordinary_search_or_cache_grammar(self):
        for search, direct, trees, args, wanted in (
            (64, 1, 4, 3, [6, 7]), (65, 1, 3, 3, [6, 7, 201, 202]),
            (213, 32, 36, 32, [6, 7, 201, 202]), (214, 32, 36, 32, [7]),
            (65, 33, 4, 3, [7]), (65, 1, 37, 3, [6, 7, 201]),
            (65, 1, 64, 32, [6, 7, 201]), (65, 1, 65, 32, [7]),
            (65, 1, 33, 33, [7]),
        ):
            with self.subTest(search=search, direct=direct, trees=trees, args=args):
                raw, _ = self._wide_capture(*self._wide_fixture(search, direct, trees, args))
                self.assertEqual([row[0] for row in raw["ordered"]], wanted)
                if args == 33:
                    self.assertTrue(all(not r[-1] for r in raw["actions"] if r[0] in (6, 201, 202)))

    def test_family_wide_requires_exact_roster_and_correlated_tree_groups(self):
        broad, link, peers = self._wide_fixture(search=66, direct=2)
        script = peers[202]
        first_tree = script.index("--out-dir") + 2
        for bad in (link[:-1], link[:-1] + link[-2:-1], link[:3] + link[5:],
                    link[:4] + [link[6]] + link[5:], link[:1] + link[1:3] * 2 + link[3:]):
            report, _ = self._wide_capture(broad, bad, peers)
            self.assertEqual([row[0] for row in report["ordered"]], [7, 201, 202])
        for bad in (script[:1] + link[1:3] + script[1:], script[:2] + [link[2]] + script[3:],
                    script[:4] + [link[4]] + script[5:],
                    script[:first_tree] + script[first_tree + 2:first_tree + 4] + script[first_tree + 2:]):
            report, _ = self._wide_capture(broad, link, {**peers, 202: bad})
            self.assertEqual([row[0] for row in report["ordered"]], [6, 7, 201])
        # An overflow sentinel cannot masquerade as a complete roster.
        broad, link, peers = self._wide_fixture(search=214)
        report, _ = self._wide_capture(broad, link[:-1], peers)
        self.assertEqual([row[0] for row in report["ordered"]], [7])

    def test_family_long_roles_commit_only_with_both_ordered_rows_after_wide_tiers(self):
        from tools.v2_oracle import bootstrap_action_family_commands as family

        broad, _, peers = self._wide_fixture(search=214, trees=33, args=33)
        long = peers[201]
        # Both ordinary wide groups appear after the long offers. Each
        # declares one fewer library and uses one fewer argument File.
        broad["depSetOfFiles"].append({"id": 4, "directArtifactIds":
            [i for i in broad["depSetOfFiles"][0]["directArtifactIds"] if i != 414]})
        for action in broad["actions"]:
            if action["primaryOutputId"] in (202, 203):
                action["inputDepSetIds"] = [4]
        peers[202] = peers[202][:3] + peers[202][5:-1]
        peers[203] = long[:1] + long[3:-1]
        fixture = broad, long, peers
        prior, before = self._wide_capture(*fixture)
        full, stats = self._wide_capture(*fixture, long_args=True)
        self.assertEqual([r[0] for r in prior["ordered"]], [7, 202, 203])
        self.assertEqual([r[0] for r in full["ordered"]], [6, 7, 201, 202, 203])
        self.assertEqual(stats["work"], before["work"])
        projected = copy.deepcopy(full)
        projected["ordered"] = [r for r in projected["ordered"] if r[0] not in (6, 201)]
        for raw in projected["actions"]:
            if raw[0] in (6, 201):
                self.assertEqual([role[1] for role in raw[7]][:2], ["wrapper", "compiler"])
                self.assertEqual(raw[6], family.rustc_word_summary(long, raw[7]))
                raw[6][4][2] += len(raw[7])
                raw[7] = []
        self.assertEqual(projected, prior)
        offered, left = before["work"][:2]
        with patch.object(graph, "RUST_WORK_LIMIT", offered - left):
            for cap, wanted in ((len(_encode(full)), full), (len(_encode(full)) - 1, prior),
                                (len(_encode(prior)), prior)):
                self.assertEqual(self._wide_capture(*fixture, long_args=True, max_wire=cap)[0], wanted)
        with patch.object(graph, "RUST_WORK_LIMIT", offered - left - 1):
            refused, _ = self._wide_capture(*fixture, long_args=True)
            self.assertEqual(refused["cohorts"][-1], [3, 0, "work_bound"])
            self.assertEqual(refused["ordered"], full["ordered"][:2])
            self.assertEqual(refused["actions"], [r for r in full["actions"] if r[0] in full["prior_prefix"]])

    def test_family_long_envless_bounds_preserve_cache_and_legacy_roles(self):
        for search, direct, trees, args, valid in (
            (214, 1, 33, 33, True), (283, 43, 64, 39, True), (284, 43, 64, 39, False),
            (213, 1, 33, 33, False), (214, 44, 33, 33, False), (214, 1, 65, 39, False),
            (214, 1, 40, 40, False), (214, 1, 33, 32, False),
        ):
            with self.subTest(search=search, direct=direct, trees=trees, args=args):
                broad, link, peers = self._wide_fixture(search, direct, trees, args)
                long = peers[201]
                if args > 32:
                    with self.assertRaisesRegex(ValueError, "wrapper operand count"):
                        graph._wrapper_operands(long, graph.PATH_LIMIT)
                else:
                    self.assertEqual(len(graph._wrapper_operands(long, graph.PATH_LIMIT)[1]), 32)
                prior, _ = self._wide_capture(broad, link, peers)
                report, _ = self._wide_capture(broad, link, peers, long_args=True)
                if not valid:
                    self.assertEqual(report, prior)
                    continue
                self.assertEqual([r[0] for r in report["ordered"]], [7, 201])
                self.assertTrue(all(not r[7] for r in report["actions"] if r[0] in (6, 202)))
                self.assertEqual(report["ordered"][-1][1], self._word_hashes(long))
                bundle = report["ordered"][-1][3]
                self.assertIsNone(bundle["env"])
                self.assertEqual([len(bundle[k]) for k in ("search", "externs", "trees", "args")],
                                 [search, direct, trees, args])

    def test_family_long_rejected_proofs_cannot_publish_partial_roles(self):
        broad, link, peers = self._wide_fixture(search=214, trees=34, args=33)
        long = peers[201]
        for invalid in (link, peers[202], long[:-1], long[:-1] + long[-2:-1],
                        long[:2] + [long[4]] + long[3:],
                        long[:1] + ["--env-file", link[2]] + long[1:],
                        long + ["--arg-file", long[2]]):
            fixture = broad, invalid, {**peers, 201: invalid}
            self.assertEqual(self._wide_capture(*fixture, long_args=True)[0], self._wide_capture(*fixture)[0])

    def _cli_fixture(self):
        broad, _, peers = self._wide_fixture(search=284, trees=51, args=39)
        directory = "bazel-out/target/bin/app/slug_cli_v2"
        root = directory + "/bootstrap_main.rs"
        broad["targets"][1]["label"] = log.CLI_OWNER
        for i, label in enumerate(("@@//app/slug_cli_v2:slug_cli_v2",
                                   "@@//app/slug_repository_helper_v2:repository_helper_image",
                                   "@@//app/slug_reapi_v2/worker:native_support_worker"), 6):
            broad["targets"].append({"id": i, "label": label, "ruleClassId": 1})
        broad["configuration"].append({"id": 3, "checksum": "e" * 64})
        fragments = broad["pathFragments"]
        for artifact, path in (
            (6, directory + "/slug"), (801, root), (802, "app/slug_cli_v2/bootstrap_main.rs"),
            (803, "bazel-out/release/bin/app/slug_repository_helper_v2/repository_helper_image"),
            (804, "bazel-out/target/bin/app/slug_reapi_v2/worker/native_support_worker"),
        ):
            parent = 0
            for label in path.split("/"):
                fragments.append({"id": len(fragments) + 1, "label": label, "parentId": parent})
                parent = len(fragments)
            if artifact == 6:
                broad["artifacts"][5]["pathFragmentId"] = parent
            else:
                broad["artifacts"].append({"id": artifact, "pathFragmentId": parent})
        # An earlier-tier 283-directory peer shares the whole prefix but
        # retains its original Source, without the CLI compile_data inputs.
        inputs = broad["depSetOfFiles"][0]["directArtifactIds"]
        broad["depSetOfFiles"].extend([{"id": 4, "directArtifactIds": [x for x in inputs if x != 484]},
                                       {"id": 5, "directArtifactIds": [802]}])
        inputs.remove(5)
        inputs.extend([804, 801, 803])
        actions = {a["primaryOutputId"]: a for a in broad["actions"]}
        for key in (7, 9, 10):
            actions[key]["targetId"] = 6
        actions[201]["inputDepSetIds"] = [4]
        for key, owner, config, deps in ((801, 2, 2, [5]), (804, 8, 2, []), (803, 7, 3, [])):
            broad["actions"].append({**actions[6], "mnemonic": "Symlink" if key == 801 else "Rustc",
                                     "targetId": owner, "configurationId": config, "inputDepSetIds": deps,
                                     "outputIds": [key], "primaryOutputId": key})
        old = peers[201]
        peers.update({201: old[:-1], 202: ["rustc"], 203: ["rustc"], 803: ["rustc"], 804: ["rustc"]})
        words = old[:85] + ["--subst", "cargo_manifest_dir=" + directory] + old[85:old.index("--") + 2]
        words.extend([root, "--crate-name=slug", "--crate-type=bin", "--edition=2024", "--out-dir=" + directory])
        words.extend(["--cfg=feature"] * (224 - len(words)))
        words[202] = "--emit=link=" + directory + "/slug"
        words.extend([old[-285].replace("derive=", "slug_cli_v2="), *old[-284:], "--sysroot=bazel-out/tool/bin/sysroot"])
        self.assertEqual((len(words), words.index("--")), (510, 189))
        return broad, words, peers

    def _cli_capture(self, broad, words, peers, **options):
        from tools.v2_oracle import bootstrap_action_family_commands as family
        with patch.object(family, "MAX_RUSTC_COHORT_ROWS", 7):
            return self._family_capture(
                broad, words, extra_words=peers, prior_prefix_count=7, ordered_words=True,
                query_batches=[[*range(5), 289, 290], range(5, 8)], cohort_window=(1, 2),
                wide_search=True, long_args=True, narrow_ids={801: 1801, 803: 1803, 804: 1804}, **options)

    def test_family_cli_commits_generated_root_and_compile_data_after_long_roles(self):
        fixture = self._cli_fixture()
        full, stats = self._cli_capture(*fixture)
        self.assertEqual([r[0] for r in full["ordered"]], [6, 7, 201])
        row = full["ordered"][0]
        self.assertEqual(row[1], self._word_hashes(fixture[1]))
        self.assertEqual(row[3]["cli"], {"root": [191, 801], "manifest": 86, "files": [803, 804]})
        self.assertEqual(row[3]["externs"], [[224, 7, "slug_cli_v2"]])
        self.assertEqual(row[3]["trees"][0][0], 88)
        self.assertEqual(len(row[3]["search"]), 284)
        prior = copy.deepcopy(full)
        del prior["ordered"][0]
        raw = next(r for r in prior["actions"] if r[0] == 6)
        self.assertEqual([r[:2] for r in raw[7]], [
            [0, "wrapper"], [190, "compiler"], [195, "primary_out_dir"], [202, "emit_link"]])
        raw[6][4][2] += len(raw[7])
        raw[7] = []
        self.assertEqual(self._cli_capture(*fixture, max_wire=len(_encode(full)))[0], full)
        short, census = self._cli_capture(*fixture, max_wire=len(_encode(full)) - 1)
        self.assertEqual(short, prior)
        self.assertNotIn("cli_source", census["work"][2])
        offered, left = stats["work"][:2]
        for budget, wanted in ((offered - left, full), (offered - left - 1, prior)):
            with patch.object(graph, "RUST_WORK_LIMIT", budget):
                self.assertEqual(self._cli_capture(*fixture)[0], wanted)

    def test_family_cli_requires_exact_root_manifest_and_two_declared_binaries(self):
        broad, words, peers = self._cli_fixture()

        def refused(candidate, argv):
            report, _ = self._cli_capture(candidate, argv, peers)
            self.assertEqual([r[0] for r in report["ordered"]], [7, 201])
            self.assertEqual(next(r[7] for r in report["actions"] if r[0] == 6), [])

        for at in (85, 86, 191, 192, 193, 195, 202, 224):
            bad = words[:]
            bad[at] = bad[at].replace("slug_cli_v2=", "other=") if at == 224 else bad[at] + "x"
            refused(broad, bad)
        for at in (195, 202, 509):
            bad = words[:]
            bad[at], bad[211] = bad[211], bad[at]
            refused(broad, bad)
        for missing in (801, 803, 804, None):
            candidate = copy.deepcopy(broad)
            inputs = candidate["depSetOfFiles"][0]["directArtifactIds"]
            if missing is None:
                inputs.append(203)
            else:
                inputs.remove(missing)
            refused(candidate, words)
        for key, field, value in ((7, "targetId", 2), (7, "configurationId", 1),
                                  (801, "configurationId", 3), (801, "targetId", 6),
                                  (803, "configurationId", 2), (804, "configurationId", 3),
                                  (804, "targetId", 7), (803, "mnemonic", "RustcMetadata")):
            candidate = copy.deepcopy(broad)
            next(a for a in candidate["actions"] if a["primaryOutputId"] == key)[field] = value
            refused(candidate, words)
        for key in (803, 804):
            candidate = copy.deepcopy(broad)
            fragments = candidate["pathFragments"]
            fragments.append({"id": len(fragments) + 1, "label": "extra.rmeta"})
            candidate["artifacts"].append({"id": 805, "pathFragmentId": len(fragments)})
            next(a for a in candidate["actions"] if a["primaryOutputId"] == key)["outputIds"].append(805)
            refused(candidate, words)
        for ids in ([], [5], [802, 5], [802, 801]):
            candidate = copy.deepcopy(broad)
            candidate["depSetOfFiles"][-1]["directArtifactIds"] = ids
            refused(candidate, words)

    def _bootstrap_window_fixture(self):
        broad, multi, peers = self._window_link_fixture()
        paths = {
            201: "bazel-out/tool/bin/tiny/libtinyjson.rlib",
            206: "bazel-out/tool/bin/external/rules_rust+/util/process_wrapper/process_wrapper",
            301: "bazel-out/tool/bin/external/rules_rust+/util/process_wrapper/bootstrap_process_wrapper.sh",
            302: "external/rules_rust+/util/process_wrapper/private/process_wrapper.sh",
        }
        fragments = broad["pathFragments"]
        for artifact, path in paths.items():
            parent = 0
            for label in path.split("/"):
                fragments.append({"id": len(fragments) + 1, "label": label, "parentId": parent})
                parent = len(fragments)
            if artifact >= 301:
                broad["artifacts"].append({"id": artifact, "pathFragmentId": parent})
            else:
                next(a for a in broad["artifacts"] if a["id"] == artifact)["pathFragmentId"] = parent
        broad["targets"].append({"id": 6, "label": "@@rules_rust+//util/process_wrapper:bootstrap_process_wrapper",
                                 "ruleClassId": 1})
        broad["actions"].append({**broad["actions"][2], "targetId": 6, "primaryOutputId": 301,
                                 "outputIds": [301], "inputDepSetIds": [6]})
        broad["depSetOfFiles"].extend([
            {"id": 4, "directArtifactIds": [301, 3, 5]},
            {"id": 5, "directArtifactIds": [201], "transitiveDepSetIds": [4]},
            {"id": 6, "directArtifactIds": [302]},
        ])
        launch = [paths[301], "--", "bazel-out/tool/bin/sysroot/bin/rustc", graph.SOURCE_ROOT]
        for primary, root in ((201, 4), (206, 5)):
            action = next(a for a in broad["actions"] if a["primaryOutputId"] == primary)
            action.update(configurationId=1, inputDepSetIds=[root])
            peers[primary] = launch + ["--out-dir=" + paths[primary].rpartition("/")[0],
                                       "--sysroot=bazel-out/tool/bin/sysroot"]
        peers[206] += ["--extern=tinyjson=" + paths[201], "-Ldependency=bazel-out/tool/bin/tiny"]
        return broad, multi, peers

    def test_family_bootstrap_script_is_separate_and_atomic_after_window_links(self):
        broad, multi, peers = self._bootstrap_window_fixture()
        default, previous = self._window_links(broad, multi, peers, window=None)
        full, stats = self._window_links(broad, multi, peers)
        self.assertEqual(default["actions"], full["actions"])
        self.assertFalse({201, 206}.intersection(row[0] for row in default["ordered"]))
        for action in (row for row in full["actions"] if row[0] in (201, 206)):
            self.assertEqual([role[1] for role in action[7]], ["compiler", "primary_out_dir"])
        proof = {"bootstrap": [0, 301]}
        self.assertEqual([row for row in full["ordered"] if row[0] in (201, 206)], [
            [201, self._word_hashes(peers[201]), [5, 4], proof],
            [206, self._word_hashes(peers[206]), [5, 4], {**proof, "extern": [6, 201, "tinyjson"]}],
        ])
        old = {**full, "ordered": [r for r in full["ordered"] if r[0] not in (201, 206)]}
        size = len(_encode(full))
        self.assertLess(stats["work"][1], previous["work"][1])
        for cap in (size + 1, size, size - 1, len(_encode(old))):
            self.assertEqual(self._window_links(broad, multi, peers, max_wire=cap)[0], full if cap >= size else old)
        work = stats["work"][0] - stats["work"][1]
        for cap in (work + 1, work, work - 1, work - (previous["work"][1] - stats["work"][1])):
            with patch.object(graph, "RUST_WORK_LIMIT", cap):
                self.assertEqual(self._window_links(broad, multi, peers)[0], full if cap >= work else old)
        peers[207] = [None]
        refused, _ = self._window_links(broad, multi, peers)
        self.assertEqual(refused["cohorts"][-1], [2, 0, "cohort_refused"])
        self.assertEqual(refused["ordered"], full["ordered"][:-2])

    def test_family_bootstrap_requires_the_declared_tool_symlink_and_its_only_source(self):
        base, multi, peers = self._bootstrap_window_fixture()
        for change in ("owner", "kind", "script_tree", "source_tree", "script_config", "tool", "aspect",
                       "symlink", "cooutput", "source_path", "generated", "empty", "extra", "cycle", "missing"):
            broad = copy.deepcopy(base)
            script = broad["actions"][-1]
            source = broad["depSetOfFiles"][-1]
            if change == "owner":
                broad["targets"][-1]["label"] = "@@rules_rust+//util:process_wrapper/bootstrap_process_wrapper"
            elif change == "kind":
                script["mnemonic"] = "Symlink"
            elif change in ("script_tree", "source_tree"):
                broad["artifacts"][-2 if change == "script_tree" else -1]["isTreeArtifact"] = True
            elif change == "script_config":
                broad["configuration"].append({"id": 7, "isTool": True, "checksum": "7" * 64})
                script["configurationId"] = 7
            elif change == "tool":
                broad["configuration"][0]["isTool"] = False
            elif change == "aspect":
                script["aspectDescriptorIds"] = [1]
            elif change == "symlink":
                script["unresolvedSymlinkTarget"] = ""
            elif change in ("cooutput", "generated"):
                if change == "cooutput":
                    script["outputIds"].append(302)
                else:
                    broad["actions"].append({**broad["actions"][1], "primaryOutputId": 302, "outputIds": [302]})
            elif change == "source_path":
                broad["pathFragments"][-2]["label"] = "foreign"
            elif change == "empty":
                source["directArtifactIds"] = []
            elif change == "extra":
                source["directArtifactIds"].append(5)
            elif change == "cycle":
                source["transitiveDepSetIds"] = [6]
            else:
                broad["depSetOfFiles"][3]["directArtifactIds"].remove(301)
            with self.subTest(change=change):
                report, _ = self._window_links(broad, multi, peers)
                self.assertEqual(len(report["actions"]), 12)
                self.assertFalse({201, 206}.intersection(row[0] for row in report["ordered"]))

    def test_family_bootstrap_requires_empty_or_exact_singleton_rustc_roster(self):
        from tools.v2_oracle import bootstrap_action_family_commands as family

        broad, multi, peers = self._bootstrap_window_fixture()

        def ordered(candidate, commands=peers):
            report, _ = self._window_links(candidate, multi, commands)
            self.assertEqual(len(report["actions"]), 12)
            return {r[0] for r in report["ordered"]} & {201, 206}

        link = peers[206]
        for invalid in (link[:-2], link[:-1], link[:-1] + [link[-1] + "/bad"],
                        link + link[-2:], link[:-1] + ["--cfg=gap", link[-1]],
                        link[:1] + ["--env-file", "env"] + link[1:],
                        link + ["--arg-file", link[3]], link + ["--"], link + ["--extern", "proc_macro"]):
            self.assertEqual(ordered(broad, {**peers, 206: invalid}), {201})
        for primary in (201, 206):
            foreign = copy.deepcopy(broad)
            next(a for a in foreign["actions"] if a["primaryOutputId"] == primary)["configurationId"] = 2
            self.assertEqual(ordered(foreign), {201, 206} - {primary})
        changed = copy.deepcopy(broad)
        changed["depSetOfFiles"][4]["directArtifactIds"] = [7]
        self.assertEqual(ordered(changed), {201})
        for extras in ([7], [7, 9, 10]):
            # A discarded over-limit roster is not proof of zero dependencies.
            changed = copy.deepcopy(broad)
            changed["depSetOfFiles"][3]["directArtifactIds"].extend(extras)
            with patch.object(family, "MAX_RUSTC_SEARCH", 1):
                self.assertEqual(ordered(changed), set())

    def _cargo_wrapper_fixture(self):
        broad, argv = self._compiler_fixture()
        fragments = broad["pathFragments"]
        leaf = fragments[broad["artifacts"][1]["pathFragmentId"] - 1]
        leaf["label"] = "cargo_toml_env_vars.env"
        prefix = "bazel-out/target/bin/"
        extract = broad["actions"][1]
        extract.update(mnemonic="ExtractCargoTomlEnvVars", configurationId=2)
        names = ("_bs.out_dir", "_bs.env", "_bs.flags", "_bs.linkflags", "_bs.linksearchpaths")
        for artifact, name in enumerate(names, 8):
            fragments.append({**leaf, "id": len(fragments) + 1, "label": name})
            broad["artifacts"].append({"id": artifact, "pathFragmentId": len(fragments),
                                       "isTreeArtifact": artifact == 8})
            broad["depSetOfFiles"][0]["directArtifactIds"].append(artifact)
        cargo = {**extract, "mnemonic": "CargoBuildScriptRun", "primaryOutputId": 8,
                 "outputIds": [8, 9, 10, 11, 12], "actionKey": "e" * 64}
        broad["actions"][4:6] = [cargo]  # replace the repeated Symlink
        tree, env, flags, linkflags, search = [prefix + name for name in names]
        # The wrapper consumes Cargo slots 1, 4, 2, 3, 0, 0, 0 in that order.
        words = [argv[0], "--env-file", prefix + leaf["label"], "--env-file", env,
                 "--arg-file", search, "--arg-file", flags, "--arg-file", linkflags,
                 "--subst", "pwd=${pwd}", "--subst", "exec_root=${exec_root}",
                 "--subst", "output_base=${output_base}", "--out-dir", tree,
                 "--subst", tree + "=" + tree, "--subst", tree + "=" + tree, *argv[3:]]
        return broad, words

    def test_family_cargo_wrapper_preserves_order_repeated_tree_and_legacy_limits(self):
        broad, words = self._cargo_wrapper_fixture()
        selected = broad["actions"][-1]
        broad["actions"].append({**selected, "primaryOutputId": 7, "outputIds": [7], "actionKey": "d" * 64})
        ids = [[2, 2], [4, 9], [6, 12], [8, 10], [10, 11], [18, 8], [20, 8], [22, 8]]
        singleton = words[:3] + words[23:]
        for peer, binding in ((singleton, [2, 2]), (words, ids)):
            with self.subTest(peer=binding):
                def capture(**options):
                    return self._family_capture(
                        broad, words, extra_words=peer, prior_prefix_count=3,
                        narrow_ids={i: i + 100 for i in (2, 8, 9, 10, 11, 12)}, **options)

                prior, previous = capture()
                report, stats = capture(ordered_words=True)
                self.assertEqual(prior["prior_prefix"], [1, 6, 7])
                self.assertEqual(stats["work"], previous["work"])
                self.assertEqual(report, {**prior, "version": 3, "ordered": [
                    [6, self._word_hashes(words), [26, 4], ids],
                    [7, self._word_hashes(peer), [peer.index(words[26]), 4], binding],
                ]})
                legacy = copy.deepcopy(report)
                for row in legacy["ordered"]:
                    if row[3] == ids:
                        row[3] = None
                size = len(_encode(report))
                offered, left, _, _ = previous["work"]
                with patch.object(graph, "RUST_WORK_LIMIT", offered - left):
                    for cap in (size, size + 1):
                        self.assertEqual(capture(ordered_words=True, max_wire=cap)[0], report)
                    for cap in (size - 1, len(_encode(legacy))):
                        self.assertEqual(capture(ordered_words=True, max_wire=cap)[0], legacy)

        words[6], words[8] = words[8], words[6]
        changed, _ = self._family_capture(broad, words, extra_words=singleton, prior_prefix_count=3, ordered_words=True)
        self.assertEqual(changed["ordered"][0][3][2:5], [[6, 10], [8, 12], [10, 11]])

    def test_family_cargo_wrapper_unsupported_shapes_keep_raw_ordered_evidence(self):
        broad, words = self._cargo_wrapper_fixture()

        def check(candidate, argv=words):
            report, _ = self._family_capture(candidate, argv, ordered_words=True, prior_prefix_count=2)
            self.assertEqual(report["prior_prefix"], [1, 6])
            self.assertEqual(report["ordered"], [[6, self._word_hashes(argv), [argv.index(words[26]), 4], None]])

        for at, replacement in ((2, words[4]), (4, words[2]), (6, words[4]), (7, "--env-file"),
                                (8, words[10]), (10, "unknown"), (12, "pwd=other"), (14, words[16]),
                                (16, words[14]), (17, "--subst"), (18, words[4]), (19, "--out-dir"),
                                (20, "foreign=" + words[18]), (22, words[18] + "=foreign")):
            with self.subTest(position=at):
                check(broad, words[:at] + [replacement] + words[at + 1:])
        check(broad, words[:23] + ["--subst", "extra=value"] + words[23:])
        # A valid key=value pair for a different declared output directory
        # still cannot replace the repeated primary tree.
        candidate = copy.deepcopy(broad)
        candidate["artifacts"][6]["isTreeArtifact"] = True
        candidate["actions"][4]["outputIds"].append(7)
        candidate["depSetOfFiles"][0]["directArtifactIds"].append(7)
        other = "bazel-out/target/bin/repeated"
        check(candidate, words[:22] + [other + "=" + other] + words[23:])
        for artifact in (2, 8, 9, 10, 11, 12):
            with self.subTest(artifact=artifact):
                candidate = copy.deepcopy(broad)
                candidate["depSetOfFiles"][0]["directArtifactIds"].remove(artifact)
                check(candidate)
                candidate = copy.deepcopy(broad)
                candidate["artifacts"][artifact - 1]["isTreeArtifact"] = artifact != 8
                check(candidate)
        for index in (1, 4):
            primary = broad["actions"][index]["primaryOutputId"]
            for change in ({"mnemonic": "Symlink"}, {"mnemonic": "FileWrite"}, {"aspectDescriptorIds": [1]},
                           {"unresolvedSymlinkTarget": ""}, {"primaryOutputId": 9}, {"primaryOutputId": float(primary)}):
                with self.subTest(producer=index, change=change):
                    candidate = copy.deepcopy(broad)
                    candidate["actions"][index].update(change)
                    check(candidate)
            candidate = copy.deepcopy(broad)
            del candidate["actions"][index]
            check(candidate)
        # A distinct producing action cannot stand in for another output of
        # the selected Cargo action, even with the same owner and family.
        cargo = broad["actions"][4]
        cargo["outputIds"].remove(10)
        check(broad)
        broad["actions"].append({**cargo, "primaryOutputId": 10, "outputIds": [10], "actionKey": "f" * 64})
        check(broad)

    def test_family_compiler_uses_declared_root_outside_spawn_inputs(self):
        broad, words = self._compiler_fixture()
        self.assertNotIn(4, broad["depSetOfFiles"][0]["directArtifactIds"])
        row, stats = self._compiler_capture(broad, words)
        self.assertEqual(row[7], [
            [i, role, artifact, hashlib.sha256(words[i].encode()).hexdigest()]
            for i, role, artifact in ((0, "wrapper", 1), (2, "wrapper_output", 6), (4, "compiler", 3),
                                      (7, "emit_link", 6), (8, "primary_out_dir", 6))])
        self.assertEqual(row[6][2], 2)
        self.assertEqual(row[6][4], [0, 0, 3])
        offered, left, spent, failed = stats["work"]
        self.assertEqual(offered, 2_000_000)
        self.assertEqual(sum(spent.values()), offered - left)
        self.assertIsNone(failed)
        self.assertEqual(spent["sysroot_output"], spent["producer"])
        self.assertEqual(spent["sysroot_pair"], 2 * stats["captured"])
        # Explicitly declaring the marker as an input cannot change the proof.
        broad["depSetOfFiles"][0]["directArtifactIds"].append(4)
        self.assertEqual(self._compiler_capture(broad, words)[0], row)

    def test_family_broad_candidates_leave_cache_for_declared_inputs(self):
        from tools.v2_oracle import bootstrap_action_family_commands as family

        broad, words = self._compiler_fixture()
        fragments = broad["pathFragments"]
        compiler = words[4]
        marker = words[6].removeprefix("--sysroot=") + "/" + graph.SYSROOT_ANCHOR
        parent = fragments[broad["artifacts"][2]["pathFragmentId"] - 1]["parentId"]
        prefix = compiler.rsplit("/", 1)[0]
        siblings = range(8, 16)
        for artifact in siblings:
            fragments.append({"id": len(fragments) + 1, "label": f"tool{artifact}", "parentId": parent})
            broad["artifacts"].append({"id": artifact, "pathFragmentId": len(fragments)})
        broad["depSetOfFiles"][0]["directArtifactIds"] = [3, *siblings]
        # After the declarations there is room for exactly the shared input
        # parent. A single candidate output ancestor would displace it.
        room = sum(len(path.encode()) + 128 for path in (compiler, marker, prefix))
        enable = family.FamilyGraphJoin.enable_path_cache

        def capture(short=0, *, foreign=False):
            def limited(tables):
                enable(tables)
                if 3 in tables["artifacts"]:  # narrow compiler ID is 30
                    tables["path_cache_left"] = room - short
                elif foreign:
                    # Same fragment number in the other decoded graph.
                    tables["pathFragments"][parent]["label"] = "other"

            with patch.object(family.FamilyGraphJoin, "enable_path_cache", staticmethod(limited)):
                return self._family_capture(broad, words)

        full, stats = capture()
        cold, misses = capture(short=1)
        self.assertEqual(full, cold)
        self.assertIn("compiler", [role[1] for role in full["actions"][1][7]])
        offered, left, spent, _ = stats["work"]
        self.assertEqual(misses["work"][2]["path"] - spent["path"], len(siblings) * prefix.count("/"))
        with patch.object(graph, "RUST_WORK_LIMIT", offered - left):
            self.assertEqual(capture()[0], full)
            self.assertEqual(capture(short=1)[0]["cohorts"], [[2, 0, "work_bound"]])
        refused, failed = capture(foreign=True)
        self.assertEqual(failed["last_refusal_stage"], "membership")
        self.assertEqual(refused["actions"], [])

    def test_family_sysroot_declarations_share_the_path_cache(self):
        from tools.v2_oracle import bootstrap_action_family_commands as family
        broad, words = self._compiler_fixture()
        join = family.FamilyGraphJoin()
        tables = join.tables(broad)
        join.enable_path_cache(tables)
        tables["sysroot_outputs"] = {}
        compiler = words[4]
        marker = words[6].removeprefix("--sysroot=") + "/" + graph.SYSROOT_ANCHOR
        quote = len(compiler.encode()) + 128
        tables["path_leaf_left"] = quote
        join.index_sysroot_output(tables, 3)
        self.assertEqual(tables["path_leaf_left"], 0)
        self.assertEqual(tables["path_cache_left"], (256 << 10) - quote)
        join.index_sysroot_output(tables, 4)
        self.assertNotIn(marker, tables["sysroot_outputs"])
        self.assertEqual(tables["sysroot_outputs"], {compiler: 3})
        # A duplicate must still invalidate the original when no space remains.
        tables["artifacts"][8] = {**tables["artifacts"][3], "id": 8}
        join.index_sysroot_output(tables, 8)
        self.assertEqual(tables["sysroot_outputs"], {compiler: None})
        self.assertEqual(tables["path_cache_left"], (256 << 10) - quote)

    def test_family_compiler_requires_exact_generated_pair(self):
        broad, words = self._compiler_fixture()
        # Equal labels and checksums do not authenticate different graph IDs.
        broad["targets"].append({**broad["targets"][2], "id": 4})
        broad["configuration"].append({**broad["configuration"][0], "id": 3})
        broad["depSetOfFiles"][0]["directArtifactIds"].append(4)
        expected, _ = self._compiler_capture(broad, words)
        expected[7].remove([4, "compiler", 3, hashlib.sha256(words[4].encode()).hexdigest()])
        expected[6][4][2] += 1

        def check(candidate):
            self.assertEqual(self._compiler_capture(candidate, words)[0], expected)

        for artifact, kind in ((3, "Symlink"), (4, "ExecutableSymlink")):
            for change in ({"mnemonic": kind}, {"aspectDescriptorIds": [1]},
                           {"unresolvedSymlinkTarget": ""}, {"primaryOutputId": 5},
                           {"primaryOutputId": float(artifact)}, {"outputIds": [artifact, 5]},
                           {"targetId": 4}, {"configurationId": 3}, {"configurationId": True}):
                with self.subTest(artifact=artifact, change=change):
                    candidate = copy.deepcopy(broad)
                    candidate["actions"][artifact - 1].update(change)
                    check(candidate)
            with self.subTest(tree=artifact):
                candidate = copy.deepcopy(broad)
                candidate["artifacts"][artifact - 1]["isTreeArtifact"] = True
                check(candidate)
            with self.subTest(omitted_producer=artifact):
                candidate = copy.deepcopy(broad)
                del candidate["actions"][artifact - 1]
                check(candidate)
        for invalid in ("executable", "wrong_root", "no_input", "foreign_input", "missing_owner", "missing_config",
                        "ambiguous_path", "ambiguous_kind", "ambiguous_owner", "ambiguous_compiler"):
            with self.subTest(invalid=invalid):
                candidate = copy.deepcopy(broad)
                compiler, marker = candidate["actions"][2:4]
                inputs = candidate["depSetOfFiles"][0]["directArtifactIds"]
                if invalid == "executable":
                    marker["isExecutable"] = True
                elif invalid == "wrong_root":
                    leaf = candidate["artifacts"][3]["pathFragmentId"]
                    candidate["pathFragments"][leaf - 1]["parentId"] = 1  # same basename, different root
                elif invalid in ("no_input", "foreign_input"):
                    inputs.remove(3)
                    if invalid == "foreign_input":
                        candidate["artifacts"].append({**candidate["artifacts"][2], "id": 8})
                        inputs.append(8)
                elif invalid in ("missing_owner", "missing_config"):
                    field = "targetId" if invalid == "missing_owner" else "configurationId"
                    compiler[field] = marker[field] = 99
                else:
                    duplicate = compiler if invalid == "ambiguous_compiler" else marker
                    original = candidate["artifacts"][duplicate["primaryOutputId"] - 1]
                    candidate["artifacts"].append({**original, "id": 8,
                                                   "isTreeArtifact": invalid == "ambiguous_kind"})
                    candidate["actions"].append({**duplicate, "primaryOutputId": 8, "outputIds": [8],
                                                 "targetId": 2 if invalid == "ambiguous_owner" else 3})
                check(candidate)
        broad["actions"].append(copy.deepcopy(broad["actions"][3]))
        with self.assertRaisesRegex(ValueError, "producer_ambiguity"):
            self._compiler_capture(broad, words)

    def test_family_compiler_requires_exact_wrapper_operand_and_one_inline_sysroot(self):
        broad, words = self._compiler_fixture()
        for replacement in ([], [words[6], words[6]], ["--sysroot=other"], ["--", words[6]],
                            ["--sysroot", "bazel-out/tool/bin/sysroot"], [words[6], "--sysroot", "other"]):
            with self.subTest(replacement=replacement):
                changed = words[:6] + replacement + words[7:]
                row, _ = self._compiler_capture(broad, changed)
                self.assertEqual([role[1] for role in row[7]],
                                 ["wrapper", "wrapper_output", "emit_link", "primary_out_dir"])
        words[4], words[5] = words[5], words[4]
        row, _ = self._compiler_capture(broad, words)
        self.assertNotIn("compiler", [role[1] for role in row[7]])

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

    def test_rustc_family_compact_roster_and_cohort_refusal(self):
        from pathlib import Path
        from tools.v2_oracle import bootstrap_action_family_commands as family
        from tools.v2_oracle_lib.bounded_process import DiskGrowthExceeded
        broad, _, paths = _fixture()
        broad["targets"] = [{"id":1,"label":"@@//pkg:rust","ruleClassId":1}]
        broad["ruleClasses"]=[{"id":1,"name":"rust_library"}]
        def action(mnemonic, primary):
            return {"mnemonic":mnemonic,"targetId":1,"configurationId":2,"executionPlatform":"@@//:platform",
                    "actionKey":hex(primary)[2:]*64,"primaryOutputId":primary,"outputIds":[primary],"inputDepSetIds":[1]}
        broad["actions"]=[action("Rustc",6),action("RustcMetadata",7)]
        narrow=copy.deepcopy(broad)
        for row in narrow["actions"]:
            primary=paths[row["primaryOutputId"]-1]
            row["arguments"]=["wrapper","--output-file",primary,"--","compiler","--edition=2024",
                              "--emit=link="+primary,"--extern=x=unknown/obj","-Ldependency=unknown/dir"]
        narrow["actions"].reverse()
        raw=_encode(broad); digest=hashlib.sha256(raw).hexdigest()
        root=Path('/virtual-held-release'); base=root/'bazel'
        api={"read_file":lambda path,cap:raw,"EDGE_CONFIGURATION_FLAGS":["--keep_going"],
             "MAX_EDGE_GRAPH_BYTES":family.graph.CAPTURE_BYTES,"TARGET":"//pkg:root"}
        calls=[]
        def capture(candidate, cap=family.MAX_SIDECAR):
            def run(argv,timeout,*,limit):
                calls.append(argv)
                if isinstance(candidate,Exception):raise candidate
                return _encode(candidate)
            return json.loads(family.capture_rustc(root,base,run,[f'--output_base={base}'],['--keep_going'],
                            root/'release-edges.json',digest,api,max_wire=cap))
        result=capture(narrow)
        self.assertEqual(result['roster'],{'Rustc':1,'RustcMetadata':1})
        # Both actions have the same exact broad/narrow input root IDs.
        measured=[]
        def run_bounded(*args,**kwargs):return _encode(narrow)
        measured_result=json.loads(family.capture_rustc(root,base,run_bounded,[f'--output_base={base}'],
            ['--keep_going'],root/'release-edges.json',digest,api,max_wire=family.MAX_SIDECAR,
            observe_capture=measured.append))
        self.assertEqual(measured_result,result)
        self.assertEqual(len(measured),1)
        stats=measured[0]
        self.assertEqual(stats['cache_hits'][2],1)
        self.assertEqual(stats['stop'],'cohorts_complete')
        self.assertEqual(stats['captured'],2)
        def prefix_capture(limit):
            observed=[]
            row=json.loads(family.capture_rustc(root,base,run_bounded,[f'--output_base={base}'],
                ['--keep_going'],root/'release-edges.json',digest,api,max_wire=family.MAX_SIDECAR,
                prior_prefix_count=limit,observe_prefix=observed.append))
            self.assertEqual(observed,[None if row['prior_prefix'] is None else tuple(row['prior_prefix'])])
            return row
        paired_prefix=prefix_capture(2)
        self.assertEqual(paired_prefix.pop('prior_prefix'),[6,7])
        self.assertEqual(paired_prefix.pop('version'),2)
        self.assertEqual(paired_prefix,{k:v for k,v in result.items() if k!='version'})
        refused_prefix=prefix_capture(1)
        self.assertIsNone(refused_prefix['prior_prefix'])
        self.assertEqual(refused_prefix['actions'],result['actions'])
        offered,left,spent,failed=stats['work']
        self.assertIsNone(failed)
        self.assertEqual(sum(spent.values()),offered-left)

        # Exact fragment identity and immediate shared parent reuse. Another
        # Artifact ID naming that path is still ambiguous inside one input set.
        fragments={1:{'id':1,'label':'external'},2:{'id':2,'label':'crate','parentId':1},
                   3:{'id':3,'label':'one','parentId':2},4:{'id':4,'label':'two','parentId':2}}
        table={'pathFragments':fragments,'artifacts':{1:{'pathFragmentId':3},
               2:{'pathFragmentId':4},3:{'pathFragmentId':3}}}
        join=family.FamilyGraphJoin(census=True);join.enable_path_cache(table)
        self.assertEqual(join.path(table,1),'external/crate/one')
        used=family.graph.RUST_WORK_LIMIT-join.work
        self.assertEqual(used,3)
        self.assertEqual(join.path(table,2),'external/crate/two')
        self.assertEqual(family.graph.RUST_WORK_LIMIT-join.work,used+2)
        self.assertEqual(join.path(table,3),'external/crate/one')
        self.assertEqual(join.cache_hits[:2],[1,1])
        self.assertEqual(sum(len(path.encode())+128 for path in table['path_cache'].values()),
                         (256<<10)-table['path_cache_left'])
        self.assertLessEqual(len(table['path_cache']),4096)
        # An admitted parent and refused leaf still share the original one
        # cache quote. There is no uncharged ancestor string allocation.
        join.enable_path_cache(table)
        table['path_cache_left']=len('external/crate')+128
        table['path_leaf_left']=0
        self.assertEqual(join.path(table,1),'external/crate/one')
        self.assertEqual(table['path_cache'],{2:'external/crate'})
        self.assertEqual(table['path_cache_left'],0)
        self.assertEqual(join.path(table,2),'external/crate/two')
        self.assertEqual(table['path_cache'],{2:'external/crate'})
        table["depSetOfFiles"]={1:{"directArtifactIds":[1,3]}}
        with self.assertRaisesRegex(ValueError,"ambiguous input"):
            join.memberships(table,{"inputDepSetIds":[1]},bounded=True)

        # Path cache purchase never lets a long child inherit an unvalidated
        # byte allowance from its already validated parent.
        from unittest.mock import patch
        with patch.object(family.graph,'PATH_LIMIT',len('external/crate/one')-1):
            limited=family.FamilyGraphJoin(census=True);limited.enable_path_cache(table)
            table['artifacts'][4]={'pathFragmentId':2}
            self.assertEqual(limited.path(table,4),'external/crate')
            with self.assertRaisesRegex(ValueError,"byte bound"):
                limited.path(table,1)
        one_short=family.FamilyGraphJoin(census=True);one_short.enable_path_cache(table)
        one_short.work=2
        with self.assertRaises(ValueError):one_short.path(table,1)
        self.assertEqual(one_short.work,0)
        self.assertEqual(one_short.exhausted,['path',0,1])
        self.assertNotIn(3,table['path_cache'])
        self.assertEqual(result['all'],[[6,'Rustc'],[7,'RustcMetadata']])
        self.assertEqual(len(calls),1)  # same owner, both configurations/families in one cohort
        self.assertIn('filter("^(//pkg:rust)$"',calls[0][2])
        self.assertEqual([row[0] for row in result['actions']],[6,7])
        self.assertEqual([role[1] for role in result['actions'][0][7]],['wrapper_output','emit_link'])
        self.assertEqual(result['actions'][0][6][2],2)  # exact delimiter and literal edition
        self.assertEqual(result['actions'][0][6][4],[1,1,3])
        for invalid in ('missing','foreign','duplicate','memo_type','memo_foreign_root'):
            bad=copy.deepcopy(narrow)
            if invalid=='missing':bad['actions'].pop()
            elif invalid=='foreign':bad['depSetOfFiles'][0]['directArtifactIds'].pop()
            elif invalid=='memo_type':bad['actions'][1]['inputDepSetIds']=[True]
            elif invalid=='memo_foreign_root':bad['actions'][1]['inputDepSetIds']=[999999]
            else:bad['actions'][1]=copy.deepcopy(bad['actions'][0])
            refused=capture(bad)
            self.assertEqual(refused['all'],result['all'])
            self.assertEqual(refused['actions'],[])
            self.assertEqual(refused['cohorts'],[[2,0,'cohort_refused']])
        limited=capture(narrow,512)
        self.assertEqual(limited['all'],result['all']);self.assertEqual(limited['actions'],[])
        seen=[]
        def no_query(*args,**kwargs):self.fail("zero wire must not run a narrow command")
        with self.assertRaises(ValueError):
            family.capture_rustc(root,base,no_query,[f'--output_base={base}'],['--keep_going'],
                            root/'release-edges.json',digest,api,max_wire=0,observe_roster=seen.append)
        self.assertEqual(seen,[result['roster']])

        def census_case(graph, selected=None, *, cap=family.MAX_SIDECAR, wrong_digest=False):
            raw=_encode(graph); digest=hashlib.sha256(raw).hexdigest()
            seen=[]; phases=[]; attempts=[]
            def run(*args,**kwargs):
                attempts.append(args)
                if selected is None:self.fail("unadmitted rows must not run a narrow command")
                return _encode(selected)
            try:
                value=json.loads(family.capture_rustc(root,base,run,[f'--output_base={base}'],['--keep_going'],
                    root/'release-edges.json','0'*64 if wrong_digest else digest,
                    {**api,'read_file':lambda path,cap:raw},max_wire=cap,observe_roster=seen.append,
                    observe_progress=phases.append))
            except family.RustcFamilyCaptureRefusal as error:
                return seen,phases[-1],str(error),attempts
            return seen,phases[-1],value,attempts

        only=copy.deepcopy(broad);only['actions'].pop()
        selected=copy.deepcopy(narrow);selected['actions']=[row for row in selected['actions'] if row['mnemonic']=='Rustc']
        census,phase,row,attempts=census_case(only,selected)
        self.assertEqual(census,[{'Rustc':1,'RustcMetadata':0}])
        self.assertEqual(row['roster'],census[0]);self.assertEqual(row['all'],[[6,'Rustc']]);self.assertEqual(len(row['actions']),1)
        self.assertEqual(phase,'serialize');self.assertEqual(len(attempts),1)
        empty=copy.deepcopy(only);empty['actions'][0]['mnemonic']='Other'
        self.assertEqual(census_case(empty),([{'Rustc':0,'RustcMetadata':0}],'roster','empty_family',[]))
        self.assertEqual(census_case(only,wrong_digest=True),([],'release_graph','release_digest',[]))
        malformed=copy.deepcopy(broad);del malformed['actions'][0]['primaryOutputId']
        self.assertEqual(census_case(malformed),([result['roster']],'primaries','primary_id',[]))
        duplicate=copy.deepcopy(broad);duplicate['actions'][1]['primaryOutputId']=6;duplicate['actions'][1]['outputIds']=[6]
        self.assertEqual(census_case(duplicate),([result['roster']],'primaries','primary_ambiguity',[]))
        wide=copy.deepcopy(only);wide['actions'][0]['outputIds']=[6,7]
        from unittest.mock import patch
        with patch.object(family.graph,'MAX_ACTION_OUTPUTS',1):
            census,phase,row,attempts=census_case(wide)
        self.assertEqual(census,[{'Rustc':1,'RustcMetadata':0}]);self.assertEqual(row['all'],[[6,'Rustc']]);self.assertEqual(row['actions'],[])
        self.assertEqual(attempts,[])
        # Two owners, one row per cohort, and one actual command refusal.
        # The second owner remains in the denominator without another command.
        other=copy.deepcopy(broad)
        other['targets'].append({'id':2,'label':'@@//pkg:other','ruleClassId':1})
        other['actions'][1]['targetId']=2
        other_raw=_encode(other);other_sha=hashlib.sha256(other_raw).hexdigest()
        other_api={**api,'read_file':lambda path,cap:other_raw}
        attempts=[]
        def failed(argv,*args,**kwargs):
            attempts.append(argv);raise RuntimeError('refused query')
        from unittest.mock import patch
        with patch.object(family,'MAX_RUSTC_COHORT_ROWS',1):
            refused=json.loads(family.capture_rustc(root,base,failed,[f'--output_base={base}'],['--keep_going'],
                root/'release-edges.json',other_sha,other_api,max_wire=family.MAX_SIDECAR))
        self.assertEqual(len(attempts),1)
        self.assertEqual(refused['all'],result['all'])
        self.assertEqual(refused['cohorts'],[[1,0,'query_refused']])
        self.assertEqual(refused['actions'],[])
        with self.assertRaises(DiskGrowthExceeded):capture(DiskGrowthExceeded('test'))
        self.assertTrue(family.rustc_literal('--edition=2024'))
        self.assertFalse(family.rustc_literal('--codegen=metadata=../foreign'))
