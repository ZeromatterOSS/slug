"""Check one Slug shell action and cleared-output replay on a local REAPI service."""

from __future__ import annotations

import argparse
from contextlib import ExitStack
import hashlib
import json
from pathlib import Path
import re
import secrets
import shutil
import stat
import tempfile

from tools.v2_oracle.scoped_run import REPO_ROOT, scratch_env, supervised_scratch_directory
from tools.v2_oracle_lib import nativelink
from tools.v2_oracle_lib.bounded_process import DiskGrowthGuard, capture
from tools.v2_oracle_lib.evidence import _validate_row
from tools.v2_oracle_lib.runner import _extract_reapi_evidence


FIXTURE = REPO_ROOT / "tests/v2_oracle/fixtures/shell-action-reapi/workspace"
OUTPUT = b"reapi"
GROWTH = 256 << 20
DIGEST = re.compile(r"[0-9a-f]{64}/(0|[1-9][0-9]*)")


def check_result(row: dict, *, backend: str, previous: str | None) -> str:
    warm = previous is not None
    # The caller selects the service. Never replace contradictory CLI evidence.
    for field, value in (("backend", backend), ("remote_service", f"local_{backend}"),
                         ("executor_boundary", "reapi")):
        if row.setdefault(field, value) != value:
            raise ValueError(f"conflicting {field}")
    failures = _validate_row(2 if warm else 1, row)
    expected = {
        "command": "build", "completed_boundary": "reapi_native_execution",
        "reapi_actions": 1, "ac_hits": int(warm), "ac_misses": int(not warm),
        "platform_properties": {"requires-bash": ""},
        "materialized_outputs": [f"{hashlib.sha256(OUTPUT).hexdigest()}/{len(OUTPUT)}"],
    }
    for key, value in expected.items():
        if type(row.get(key)) is not type(value) or row[key] != value:
            failures.append(f"expected {key}={value!r}, got {row.get(key)!r}")
    digests = row.get("action_digests")
    if (row.get("success") is not True or not isinstance(digests, list) or len(digests) != 1
            or not isinstance(digests[0], str) or not re.fullmatch(r"[0-9a-f]{64}/[1-9][0-9]*", digests[0])):
        failures.append("expected one successful action and its SHA-256/size")
    else:
        uploads = row.get("uploaded_digests")
        if warm:
            if digests[0] != previous or uploads != []:
                failures.append("replay must reuse the action digest without uploads")
        elif (not isinstance(uploads, list) or digests[0] not in uploads
              or not all(isinstance(blob, str) and DIGEST.fullmatch(blob) for blob in uploads)):
            failures.append("expected cold CAS uploads including the new Action")
    if failures:
        raise ValueError(", ".join(failures))
    return digests[0]


def run(slug: Path, scratch: Path, actiond_port: int | None) -> list[dict]:
    slug = slug.resolve(strict=True)
    with supervised_scratch_directory(scratch, GROWTH) as root, ExitStack() as cleanup:
        growth = DiskGrowthGuard(root, GROWTH)
        if actiond_port is None:
            binary = nativelink.discover_nativelink_binary()
            if binary is None:
                raise FileNotFoundError("set SLUG_V2_NATIVELINK_BIN or select --actiond-port")
            service = nativelink.start_nativelink(binary.resolve(), root / "n", ("requires-bash=",))
            cleanup.callback(nativelink.stop_nativelink, service)
            backend, endpoint = "nativelink", service.endpoint
        else:
            if not 1 <= actiond_port <= 65535:
                raise ValueError("actiond port must be in 1..65535")
            backend, endpoint = "actiond", f"grpc://127.0.0.1:{actiond_port}"

        workspace = root / "w"
        shutil.copytree(FIXTURE, workspace)
        # A persistent VM may already have the unmodified fixture in its AC.
        # Change the shell command once, keeping it identical across both builds.
        definition = workspace / "pkg/defs.bzl"
        command = "printf reapi > $1"
        source = definition.read_text(encoding="utf-8")
        if source.count(command) != 1:
            raise ValueError("shell-action-reapi fixture command changed")
        definition.write_text(source.replace(command, f"{command} # {secrets.token_hex(16)}"), encoding="utf-8")
        argv = [str(slug), "build", "//pkg:probe", "--lockfile_mode=off",
                f"--remote_executor={endpoint}", "--remote_default_exec_properties=requires-bash="]
        rows = []
        previous = None
        for lane in ("cold", "replay"):
            result = capture(argv, cwd=workspace, env=scratch_env(root), timeout=25, disk_growth=growth)
            stderr = result.stderr.decode(errors="replace")
            row = _extract_reapi_evidence(stderr)
            if result.returncode or row is None:
                raise RuntimeError(f"{backend} {lane} failed ({result.returncode}): {stderr[-1200:]}")
            previous = check_result(row, backend=backend, previous=previous)
            row["lane"] = lane
            public = workspace / "bazel-out"
            output, = public.glob("*/bin/pkg/probe.txt")
            info = output.lstat()
            if (not stat.S_ISREG(info.st_mode) or stat.S_IMODE(info.st_mode) != 0o555
                    or info.st_size != len(OUTPUT) or output.read_bytes() != OUTPUT):
                raise ValueError(f"{lane} did not publish the expected regular file")
            row["output_path"] = str(output.relative_to(workspace))
            row["output_mode"] = stat.S_IMODE(info.st_mode)
            if rows and rows[0]["output_path"] != row["output_path"]:
                raise ValueError("replay changed the output path")
            rows.append(row)
            if lane == "cold":
                shutil.rmtree(public)
        return rows


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--slug", type=Path, default=Path("target/debug/slug"))
    parser.add_argument("--scratch-dir", type=Path, default=Path(tempfile.gettempdir()))
    parser.add_argument("--actiond-port", type=int, help="use an existing loopback actiond instead of managed NativeLink")
    args = parser.parse_args()
    for record in run(args.slug, args.scratch_dir, args.actiond_port):
        print(json.dumps(record, sort_keys=True))
