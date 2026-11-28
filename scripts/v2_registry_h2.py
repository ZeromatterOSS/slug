#!/usr/bin/env python3
"""Run the native Registry H2 cancellation and recovery test with a local TLS peer."""

import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

CASE = (
    "runtime::dice::tests::local_registry_retirement_tests::"
    "observed_h2_registry_retires_cancelled_epoch_and_reopens_same_runtime"
)
PEER = Path(__file__).resolve().with_name("v2_registry_h2_peer.mjs")


def certificates(state):
    (state / "leaf.ext").write_text("basicConstraints=critical,CA:FALSE\nsubjectAltName=DNS:localhost\n")
    key = ["-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes"]
    for argv in (
        ["req", "-x509", *key, "-subj", "/CN=Slug Registry test root",
         "-addext", "basicConstraints=critical,CA:TRUE", "-days", "2",
         "-keyout", "root.key", "-out", "root.pem"],
        ["req", "-new", *key, "-subj", "/CN=localhost", "-keyout", "leaf.key", "-out", "leaf.csr"],
        ["x509", "-req", "-in", "leaf.csr", "-CA", "root.pem", "-CAkey", "root.key",
         "-CAcreateserial", "-days", "1", "-extfile", "leaf.ext", "-out", "leaf.pem"],
    ):
        subprocess.run(
            ["openssl", *argv], cwd=state, timeout=5, check=True, stdout=subprocess.DEVNULL,
        )


def verify(binary, state):
    listing = subprocess.check_output([binary, "--ignored", "--list", "--exact", CASE], timeout=5)
    if f"{CASE}: test".encode() not in listing:
        raise ValueError("the supplied binary did not list the Registry H2 test")
    certificates(state)
    peer = subprocess.Popen(["node", PEER, state], stdout=subprocess.DEVNULL)
    try:
        port_file = state / "port"
        deadline = time.monotonic() + 5
        while not port_file.exists():
            if peer.poll() is not None or time.monotonic() >= deadline:
                raise RuntimeError("Registry H2 peer did not become ready")
            time.sleep(0.01)
        port = int(port_file.read_text())
        env = {
            **os.environ,
            "SSL_CERT_FILE": str(state / "root.pem"),
            "SLUG_TEST_H2_REGISTRY_STATE": str(state),
            "SLUG_TEST_H2_REGISTRY_URL": f"https://localhost:{port}",
        }
        result = subprocess.run(
            [binary, "--ignored", "--exact", CASE], env=env, timeout=35, capture_output=True,
        )
        sys.stdout.buffer.write((result.stdout + result.stderr)[-8192:])
        if result.returncode or b"1 passed; 0 failed" not in result.stdout:
            return 1
        sys.stdout.buffer.write((state / "events").read_bytes())
        return 0
    finally:
        peer.terminate()
        try:
            peer.wait(timeout=3)
        except subprocess.TimeoutExpired:
            peer.kill()
            peer.wait(timeout=3)


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit(f"usage: {sys.argv[0]} <compiled slug_core_v2 test executable>")
    with tempfile.TemporaryDirectory(prefix="slug-registry-h2-") as directory:
        raise SystemExit(verify(Path(sys.argv[1]).resolve(strict=True), Path(directory)))
