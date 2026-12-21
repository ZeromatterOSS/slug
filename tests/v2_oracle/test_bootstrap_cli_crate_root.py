import hashlib
import json
import os
from contextlib import contextmanager, nullcontext
from dataclasses import replace
from pathlib import Path
import shutil
import tempfile
import unittest

from tools.v2_oracle import bazel_compact_log as log
from tools.v2_oracle import bootstrap_cli_crate_root as cli


PRIMARY = "bazel-out/opt/bin/app/slug_cli_v2/slug"
PARAM = PRIMARY + "-0.params"
ROOT = "bazel-out/opt/bin/app/slug_cli_v2/bootstrap_main.rs"
PAYLOAD = (ROOT + "\n--crate-name=slug\n").encode()
ARGV = ["wrapper", "rustc", ROOT, "--crate-name=slug"]
INVOCATION = "a8dd4841-86dc-4043-a67b-000000000001"
OUTPUT = b"installed executable"


def graph(narrow):
    # IDs differ across the two captures. The primary isn't the first output.
    offset = 10 if narrow else 0
    fragments, artifacts = [], []
    for i, path in enumerate((PRIMARY, PRIMARY + ".d", ROOT), 1):
        parent = 0
        for label in path.split("/"):
            fragment = len(fragments) + 1
            fragments.append(dict(id=fragment, parentId=parent, label=label))
            parent = fragment
        artifacts.append(dict(id=offset+i, pathFragmentId=parent))
    rustc = dict(mnemonic="Rustc", targetId=1, configurationId=1, executionPlatform="//:platform",
                 actionKey="a" * 64, inputDepSetIds=[1], primaryOutputId=offset+1,
                 outputIds=[offset+2, offset+1])
    actions = [rustc]
    if narrow:
        rustc["arguments"] = ARGV.copy()
    else:
        actions.append(dict(mnemonic="Symlink", outputIds=[3], primaryOutputId=3))
    return dict(actions=actions, pathFragments=fragments, artifacts=artifacts,
                targets=[dict(id=1, label=cli.TARGET if narrow else log.CLI_OWNER, ruleClassId=1)],
                ruleClasses=[dict(id=1, name="rust_binary")], configuration=[dict(id=1, checksum="b" * 64)],
                depSetOfFiles=[dict(id=1, directArtifactIds=[offset+3])])


def wire(value):
    return json.dumps(value).encode()


def compact(*, owner=cli.TARGET, runner="local", hit=0, repeat=1, payload=PAYLOAD):
    # Framed ExecLogEntry records. The test decoder passes this stream through
    # so the production reader still verifies references, EOF and the files.
    def varint(n):
        return bytes([n]) if n < 128 else bytes([128 | (n & 127)]) + varint(n >> 7)

    def field(number, value):
        if isinstance(value, int):
            return varint(number << 3) + varint(value)
        return varint(number << 3 | 2) + varint(len(value)) + value

    def record(kind, data, identity=0):
        row = (field(1, identity) if identity else b"") + field(kind, data)
        return varint(len(row)) + row

    def file(identity, path, data):
        digest = field(1, hashlib.sha256(data).hexdigest().encode()) + field(2, len(data))
        return record(3, field(1, path.encode()) + field(2, digest), identity)

    invocation = record(2, field(1, b"SHA-256") + field(4, INVOCATION.encode()))
    files = file(1, PARAM, payload) + file(2, PRIMARY + ".d", b"dep") + file(3, PRIMARY, OUTPUT)
    inputs = record(6, field(5, 1), 4)
    spawn = record(7, field(1, b"wrapper") + field(1, b"rustc") + field(1, ("@" + PARAM).encode())
                   + field(4, 4) + field(6, field(5, 2)) + field(6, field(5, 3))
                   + field(7, owner.encode()) + field(8, b"Rustc") + field(11, runner.encode()) + field(12, hit))
    return invocation + files + inputs + spawn * repeat


class CliCrateRootTests(unittest.TestCase):
    def setUp(self):
        self.broad, self.narrow = graph(False), graph(True)

    def select(self):
        return cli.select(wire(self.broad), wire(self.narrow))

    def test_exact_action_order_membership_and_cli_scope(self):
        self.assertEqual(self.select(), log.SelectedRustc(
            "b" * 64, "a" * 64, PRIMARY, (PRIMARY + ".d", PRIMARY), tuple(ARGV), owner=log.CLI_OWNER))
        action = self.narrow["actions"][0]
        for row, field, changed in (
            (self.narrow["targets"][0], "label", log.OWNER),
            (self.narrow["configuration"][0], "checksum", "c" * 64),
            (self.narrow["ruleClasses"][0], "name", "rust_library"),
            (action, "executionPlatform", "//:other"), (action, "actionKey", "d" * 64),
            (action, "outputIds", [11, 12]), (action, "arguments", []),
            (action, "arguments", ["rustc", "\ud800"]), (action, "arguments", ["x"] * (log.MAX_ARGV + 1)),
            (action, "inputDepSetIds", [False]), (action, "primaryOutputId", 12),
            (self.narrow["depSetOfFiles"][0], "directArtifactIds", [11]),
            (self.narrow["pathFragments"][-1], "label", ".."),
            (self.broad["actions"][1], "outputIds", [1]),
            (self.narrow, "actions", [action, action]), (self.broad, "actions", self.broad["actions"] * 2),
        ):
            with self.subTest(field=field, changed=repr(changed)[:50]):
                old, row[field] = row[field], changed
                try:
                    with self.assertRaises(ValueError):
                        self.select()
                finally:
                    row[field] = old
        for change in ("tool", "tree", "wrong_primary", "non_cli"):
            self.broad, self.narrow = graph(False), graph(True)
            for data in (self.broad, self.narrow):
                if change == "tool":
                    data["configuration"][0]["isTool"] = True
                elif change == "tree":
                    data["artifacts"][1]["isTreeArtifact"] = True
                elif change == "wrong_primary":
                    data["pathFragments"][data["artifacts"][0]["pathFragmentId"] - 1]["label"] = "slug2"
                else:
                    data["targets"][0]["label"] = log.OWNER
            with self.subTest(change=change), self.assertRaises(ValueError):
                self.select()

    def test_local_spawn_binds_exact_materialized_bytes_and_primary_mode(self):
        selection = self.select()
        with tempfile.TemporaryDirectory() as temp:
            base = Path(temp)
            root = base / "execroot/main"
            (root / PRIMARY).parent.mkdir(parents=True)
            (root / PRIMARY).write_bytes(OUTPUT)
            (root / PRIMARY).chmod(0o555)
            (root / (PRIMARY + ".d")).write_bytes(b"dep")
            (root / PARAM).write_bytes(PAYLOAD)
            fd = os.open(base, log.DIRECTORY_FLAGS)
            self.addCleanup(os.close, fd)

            def capture(data, selected=selection, decode=nullcontext):
                (base / "execution.zst").write_bytes(data)
                return cli.capture(selected, fd, "execution.zst", "execroot/main", INVOCATION, decode)

            def digest(data):
                return f"{hashlib.sha256(data).hexdigest()}/{len(data)}"

            self.assertEqual(capture(compact()), {"bazel": {
                "target": cli.TARGET, "runner": "local", "spawn_rows": 1, "primary": PRIMARY,
                "output_digest": digest(OUTPUT), "param_path": PARAM, "param_argv_index": 2,
                "param_digest": digest(PAYLOAD), "param_lines": 2, "param_first_word_digest": digest(ROOT.encode()),
            }})
            for bad in (compact(owner=log.OWNER), compact(hit=1), compact(runner="remote"),
                        compact(repeat=0), compact(repeat=2), compact()[:-1]):
                with self.assertRaises(ValueError):
                    capture(bad)
            with self.assertRaises(ValueError):
                capture(compact(), replace(selection, owner=log.OWNER))
            with self.assertRaises(ValueError):
                capture(compact(), replace(selection, arguments=tuple(reversed(ARGV))))
            (root / PARAM).write_bytes(PAYLOAD + b"x")
            with self.assertRaises(ValueError):
                capture(compact())
            (root / PARAM).write_bytes(PAYLOAD)
            (root / PRIMARY).chmod(0o444)
            with self.assertRaisesRegex(ValueError, "executable"):
                capture(compact())
            (root / PRIMARY).chmod(0o555)

            @contextmanager
            def replaced(stream):
                yield stream
                prior = root.rename(base / "retired")
                shutil.copytree(prior, root)

            with self.assertRaisesRegex(ValueError, "execution root changed"):
                capture(compact(), decode=replaced)
