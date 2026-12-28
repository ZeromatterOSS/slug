import hashlib
from contextlib import contextmanager
import unittest

from tools.v2_oracle import bazel_compact_log as log
from tools.v2_oracle.bazel_compact_log import (
    CompactRefusal, OWNER, Reason, SelectedRustc, framed, read_compact, verify_materialized,
)


class BazelCompactLogTest(unittest.TestCase):
    def test_selected_spawn_and_materialized_bytes(self):
        from io import BytesIO
        from types import SimpleNamespace
        from unittest.mock import patch

        def v(value):
            if value < 128:
                return bytes([value])
            return bytes([128 | (value & 127)]) + v(value >> 7)

        def p(number, value):
            return v(number << 3) + v(value) if isinstance(value, int) else v(number << 3 | 2) + v(len(value)) + value

        def event(kind, *payload, entry_id=0):
            data = (p(1, entry_id) if entry_id else b"") + p(kind, b"".join(payload))
            return v(len(data)) + data

        uid = "a8dd4841-86dc-4043-a67b-000000000001"
        primary, secondary = ("bazel-out/test/bin/cache.rlib", "bazel-out/test/bin/cache.rmeta")
        selection = SelectedRustc("a" * 64, "b" * 64, primary, (primary, secondary), ("rustc", "src/lib.rs"))
        param = primary + "-0.params"

        def file(path, value, entry_id):
            digest = p(1, hashlib.sha256(value).hexdigest().encode()) + p(2, len(value))
            return event(3, p(1, path.encode()), p(2, digest), entry_id=entry_id)

        inv = event(2, p(1, b"SHA-256"), p(4, uid.encode()))
        rows = inv + file(param, b"src/lib.rs\n", 1) + file(primary, b"archive", 2) + file(secondary, b"metadata", 3)
        sets = event(6, p(5, b"\x01"), entry_id=4) + event(6, p(4, b"\x04\x04"), entry_id=5)

        def spawn(outputs=(2, 3), inputs=5, *, hit=0, owner=OWNER, argument=None):
            return event(
                7, p(1, b"rustc"), p(1, (argument or "@" + param).encode()), p(4, inputs),
                *(p(6, p(5, n)) for n in outputs), p(7, owner.encode()), p(8, b"Rustc"),
                p(11, b"local"), p(12, hit),
            )

        read = lambda data, invocation=uid: read_compact(BytesIO(data), invocation, (selection,))
        proof = read(rows + sets + spawn())
        args, path, digest, outputs = proof[primary]
        assert args == ("rustc", "@" + param) and path == param and digest.size == len(b"src/lib.rs\n")
        assert tuple(x[0] for x in outputs) == (primary, secondary)

        # The configured Loading test may reuse the same compact codec, but
        # its own selected owner must be authenticated at the SpawnExec.
        from dataclasses import replace
        loading = replace(selection, owner=log.LOADING_TEST_OWNER)
        assert primary in read_compact(
            BytesIO(rows + sets + spawn(owner=log.LOADING_TEST_OWNER)), uid, (loading,))
        assert primary in read_compact(
            BytesIO(rows + sets + spawn(owner=log.LOADING_TEST_OWNER.removeprefix("@@"))), uid, (loading,))
        for selected, actual in ((loading, OWNER), (selection, log.LOADING_TEST_OWNER),
                                 (replace(selection, owner="@@//foreign:cache"), "@@//foreign:cache")):
            with self.assertRaises(CompactRefusal):
                read_compact(BytesIO(rows + sets + spawn(owner=actual)), uid, (selected,))
        negatives = (
            (rows + sets + spawn(), uid.replace("0001", "0002")),
            (rows + sets + spawn((3, 2)), uid),
            (rows + sets + spawn((2,)), uid),
            (rows + sets + spawn() + spawn(), uid),
            (rows + sets + spawn(hit=1), uid),
            (rows + sets + spawn(owner="@@//foreign:cache"), uid),
            (rows + sets + spawn(argument="@foreign.params"), uid),
            (rows + sets + spawn(inputs=2), uid),
            (rows + event(6, p(5, b"\x06"), entry_id=5) + spawn(), uid),
            (rows + file(param, b"other\n", 6) + event(6, p(5, b"\x01\x06"), entry_id=5) + spawn(), uid),
            (rows + sets + spawn()[:-1], uid),
            (rows + sets + spawn() + b"\x81", uid),
            (rows + sets + spawn() + inv, uid),
        )
        for data, invocation in negatives:
            try:
                read(data, invocation)
            except CompactRefusal:
                continue
            raise AssertionError("accepted an invalid compact receipt")

        # Matching the output path cannot substitute for the selected target.
        cli = replace(selection, owner=log.CLI_OWNER)
        for label in (log.CLI_OWNER, log.CLI_OWNER.removeprefix("@@")):
            self.assertIn(primary, read_compact(BytesIO(rows + sets + spawn(owner=label)), uid, (cli,)))
        for chosen, label, reason in (
            (selection, log.CLI_OWNER, Reason.SELECTED_SPAWN_OWNER_DIFFERS),
            (cli, OWNER, Reason.SELECTED_SPAWN_OWNER_DIFFERS),
            (replace(cli, owner="//app/slug_cli_v2:slug"), log.CLI_OWNER, Reason.INVALID_SELECTED_RUSTC_ACTION),
            (replace(cli, owner="@@//other:slug"), "@@//other:slug", Reason.INVALID_SELECTED_RUSTC_ACTION),
        ):
            with self.assertRaises(CompactRefusal) as rejected:
                read_compact(BytesIO(rows + sets + spawn(owner=label)), uid, (chosen,))
            self.assertEqual(rejected.exception.reason, reason.value)

        cases = (
            (rows + sets + spawn(), uid.replace("0001", "0002"), Reason.INVOCATION_ID_DIFFERS),
            (event(2, p(1, b"SHA-1"), p(4, uid.encode())), uid, Reason.DIGEST_FUNCTION_DIFFERS),
            (rows + sets + spawn((3, 2)), uid, Reason.SELECTED_SPAWN_OUTPUT_ORDER_OR_SET_DIFFERS),
            (rows + sets + spawn() + spawn(), uid, Reason.SELECTED_SPAWN_PRODUCER_REPEATED),
            (rows + sets + spawn(hit=1), uid, Reason.SELECTED_SPAWN_CACHE_HIT),
            (rows + sets + event(6, p(5, b"\x02"), entry_id=6) + spawn(inputs=6),
             uid, Reason.SELECTED_SPAWN_PARAMETER_INPUT_ABSENT),
            (rows + sets, uid, Reason.MISSING_SELECTED_EXECUTION),
        )
        for data, invocation, expected in cases:
            try:
                read(data, invocation)
            except CompactRefusal as error:
                assert error.reason == expected.value
            else:
                raise AssertionError("expected a bounded compact refusal")

        with patch(log.__name__ + ".MAX_ENTRIES", 2):
            assert len(list(framed(BytesIO(inv * 2)))) == 2
            try:
                list(framed(BytesIO(inv * 3)))
            except CompactRefusal as error:
                assert error.reason == Reason.ENTRY_COUNT_LIMIT.value
            else:
                raise AssertionError("accepted an extra compact frame")

        materialized = {param: b"src/lib.rs\n", primary: b"archive", secondary: b"metadata"}

        @contextmanager
        def open_fixture(base_fd, path):
            assert base_fd == 10 and path.startswith("execroot/main/")
            contents = materialized[path.removeprefix("execroot/main/")]
            yield BytesIO(contents), SimpleNamespace(st_size=len(contents), st_mode=0o100644)

        with patch(log.__name__ + ".open_owned_file", open_fixture):
            receipt = verify_materialized(10, "execroot/main", (selection,), proof)[primary]
            assert receipt["parameter_bytes"] == materialized[param]
            assert receipt["parameter_argument"] == 1 and len(receipt["outputs"]) == 2

            cases = (
                {param: b"src/LIB.rs\n"},
                {primary: b"ARCHIVE"},
                {secondary: b"METADATA"},
            )
            for edits in cases:
                path, = edits
                original = materialized[path]
                materialized.update(edits)
                try:
                    verify_materialized(10, "execroot/main", (selection,), proof)
                except ValueError:
                    pass
                else:
                    raise AssertionError("accepted changed materialized compact bytes")
                finally:
                    materialized[path] = original

            other = SelectedRustc(selection.configuration, selection.action_key, selection.primary,
                                  selection.outputs, ("rustc", "other.rs"))
            try:
                verify_materialized(10, "execroot/main", (other,), proof)
            except ValueError:
                pass
            else:
                raise AssertionError("accepted different paired logical argv")
