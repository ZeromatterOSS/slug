import base64
import hashlib
from pathlib import Path
import tempfile
import unittest

from tools.v2_oracle import bootstrap_rustc_dirname as witness


def _stream(groups):
    return witness.HEADER.pack(witness.MAGIC, len(groups), max(groups) + 1) + b"".join(
        witness.ROW.pack(27 + index, group) for index, group in enumerate(groups)
    )


def _wire(data):
    return base64.b64encode(data).decode("ascii"), f"{hashlib.sha256(data).hexdigest()}/{len(data)}"


class BootstrapRustcDirnameTest(unittest.TestCase):
    def test_reviewed_bazel_rustc_formatter_bytes(self):
        self.assertEqual(hashlib.sha256(witness.formatter_bytes()).hexdigest(), witness.FORMATTER_SHA256)

    def test_bazel_rustc_dirname_group_sequence_is_bounded_and_exact(self):
        valid = _stream((0, 1, 0))
        self.assertEqual(witness.decode_group_stream(*_wire(valid)), (valid, 3, 2))
        invalid_streams = (
            (_stream((0, 2, 1)), "group order"),
            (valid + b"\0", "group header"),
            (valid[:12] + b"\0" * 4 + valid[16:], "artifact ID"),
        )
        for data, reason in invalid_streams:
            with self.subTest(reason=reason), self.assertRaisesRegex(ValueError, reason):
                witness.decode_group_stream(*_wire(data))
        encoded, _ = _wire(valid)
        with self.assertRaisesRegex(ValueError, "digest"):
            witness.decode_group_stream(encoded, "a" * 64 + "/30")
        maximum = _stream((0,) * witness.MAX_GROUPS)
        self.assertEqual(witness.decode_group_stream(*_wire(maximum)),
                         (maximum, witness.MAX_GROUPS, 1))
        with self.assertRaisesRegex(ValueError, "bound"):
            witness.decode_group_stream(*_wire(_stream((0,) * (witness.MAX_GROUPS + 1))))

    def test_bazel_rustc_dirname_sidecar_requires_graph_and_never_overwrites(self):
        graph_body = b"{}"
        graph_sha256 = hashlib.sha256(graph_body).hexdigest()
        data = _stream((0, 1, 0))
        encoded, digest = _wire(data)
        record = {
            "scope": "bazel_only", "graph_sha256": graph_sha256,
            "primary": "bazel-out/config/bin/app/slug_cli_v2/slug",
            "parameter_digest": "2" * 64 + "/81", "range_digest": "3" * 64 + "/62",
            "contributors": 3, "directories": 2, "group_stream": encoded,
            "group_stream_digest": digest,
        }
        with tempfile.TemporaryDirectory(prefix="slug-rustc-dirname-") as directory:
            root = Path(directory)
            graph = root / "release-edges.json"
            graph.write_bytes(graph_body)
            sidecar = root / witness.SIDECAR
            with self.assertRaisesRegex(ValueError, "captured graph"):
                witness.write_fixture_sidecar(graph, "4" * 64, record)
            with self.assertRaisesRegex(ValueError, "group counts"):
                witness.write_fixture_sidecar(graph, graph_sha256, dict(record, contributors=True))
            self.assertFalse(sidecar.exists())
            result = witness.write_fixture_sidecar(graph, graph_sha256, record)
            self.assertEqual(result["path"], str(sidecar))
            self.assertEqual(result["sha256"], digest.split("/")[0])
            self.assertEqual(sidecar.read_bytes(), data)
            with self.assertRaises(FileExistsError):
                witness.write_fixture_sidecar(graph, graph_sha256, record)
            self.assertEqual(sidecar.read_bytes(), data)
