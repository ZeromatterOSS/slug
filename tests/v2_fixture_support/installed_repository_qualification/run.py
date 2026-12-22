"""Qualify the ordinary installed CLI through one-shot and retained Cquery."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import fcntl
import json
import mmap
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys

FIXTURE = Path(__file__).resolve().parent
ROOT = FIXTURE.parents[2]
if __package__ in (None, ""):
    sys.path.insert(0, str(ROOT))

from tools.v2_oracle.installed_daemon_witness import InstalledDaemon
from tools.v2_oracle.scoped_run import scratch_env, supervised_scratch_directory
from tools.v2_oracle_lib.bounded_process import capture

LABEL = re.compile(rb"//:installed_qualification \(slugcfg-v2:[0-9a-f]{64}\)\n")
WITNESS = re.compile(rb"confinement-ok ([AB]) ([0-9a-f]{32})\n")
REFUSAL = (b'{"error":"cquery_runtime_error","command":"cquery","message":"typed cquery command failed: '
           b'selected extension process checkpoint was refused '
           b'(ordinal=0 stage=admission reason=selected extension execution is disabled)","runtime_mode":"')
DAEMON_REFUSAL = re.compile(re.escape(REFUSAL) + rb'daemon","invalidated_files":(?:0|[1-9][0-9]*)}\n')
HELPER_LIMIT = 1024 * 1024
HELPER_SEALS = fcntl.F_SEAL_SEAL | fcntl.F_SEAL_WRITE | fcntl.F_SEAL_SHRINK | fcntl.F_SEAL_GROW


def bundled_helper(pid, binary):
    process = Path("/proc") / str(pid)
    helpers = []
    for path in (process / "fd").iterdir():
        try:
            target = str(path.readlink())
        except FileNotFoundError:
            continue
        if target == "/memfd:slug-release-repository-helper (deleted)":
            helpers.append(path)
    if len(helpers) != 1:
        raise RuntimeError("installed daemon must retain one bundled helper descriptor")
    helper = helpers[0]
    flags_line = next(line for line in (process / "fdinfo" / helper.name).read_text().splitlines()
                      if line.startswith("flags:"))
    flags = int(flags_line.split()[1], 8)
    if flags & os.O_ACCMODE != os.O_RDONLY or not flags & os.O_CLOEXEC:
        raise RuntimeError("bundled helper descriptor must be read-only and close-on-exec")
    with helper.open("rb") as source:
        image = os.fstat(source.fileno())
        if (not stat.S_ISREG(image.st_mode) or stat.S_IMODE(image.st_mode) != 0o555
                or image.st_nlink != 0 or fcntl.fcntl(source, fcntl.F_GET_SEALS) != HELPER_SEALS):
            raise RuntimeError("bundled helper image is not an anonymous sealed executable")
        body = source.read(HELPER_LIMIT + 1)
    if len(body) != image.st_size or len(body) > HELPER_LIMIT or not body.startswith(b"\x7fELF"):
        raise RuntimeError("bundled helper ELF size is out of bounds")
    with binary.open("rb") as source, mmap.mmap(source.fileno(), 0, access=mmap.ACCESS_READ) as cli:
        if cli.find(body) < 0:
            raise RuntimeError("daemon helper bytes differ from the embedded CLI image")
    return image.st_dev, image.st_ino


def check_host():
    uid = os.geteuid()
    if uid == 0 or os.getresuid() != (uid, uid, uid):
        raise RuntimeError("qualification requires the unprivileged CLI user")
    launcher = Path("/usr/bin/bwrap").lstat()
    if launcher.st_uid != 0 or not stat.S_ISREG(launcher.st_mode):
        raise RuntimeError("qualification requires a root-owned /usr/bin/bwrap")
    capture(
        ["/usr/bin/python3", "-I", "-c",
         "import socket; socket.socket(socket.AF_UNIX, socket.SOCK_STREAM).close()"],
        cwd=ROOT, timeout=5, max_bytes=8192,
    ).check_returncode()


def qualify(binary, parent):
    check_host()
    with supervised_scratch_directory(parent) as evidence:
        pid, contender_pid = _run_checks(binary, evidence)
    print(f"Passed one-shot, retained A/A/B/A and checkpoint refusal/recovery on daemon {pid}, "
          f"and contended daemon {contender_pid}")


def prepare_workspace(destination, host_input):
    workspace = shutil.copytree(FIXTURE / "workspace", destination)
    extension = workspace / "ext.bzl"
    source = extension.read_text()
    marker = '"__HOST_INPUT__"'
    if source.count(marker) != 1:
        raise ValueError("expected one Host input in the qualification rule")
    extension.write_text(source.replace(marker, json.dumps(str(host_input))))
    return workspace


def check_witness(name, stderr, expected, seen):
    match = WITNESS.fullmatch(stderr)
    if match is None or match[1] != expected:
        raise RuntimeError(f"{name} did not report the expected confinement and Host witness")
    if match[2] in seen:
        raise RuntimeError(f"{name} repeated an earlier Execute witness")
    seen.add(match[2])


@contextmanager
def pending_extension(workspace):
    extension = workspace / "ext.bzl"
    original = extension.read_bytes()
    marker = b'def _extension(_ctx):\n    _proof(name = "proof")\n'
    if original.count(marker) != 1:
        raise ValueError("expected one qualification extension")
    pending = b'''def _extension(ctx):
    print("speculative extension print")
    p = ctx.path("config").get_child("input")
    ctx.file(p, "earlier", executable = False)
    ctx.file(p, "final", executable = True)
    _proof(name = "proof")
    ctx.execute(["generator", p])
    fail("unexpected extension continuation")
'''
    try:
        extension.write_bytes(original.replace(marker, pending))
        yield
    finally:
        extension.write_bytes(original)


def check_checkpoint(result, *, daemon):
    # Match the full error frame to exclude speculative prints and repository witnesses.
    refused = DAEMON_REFUSAL.fullmatch(result.stderr) if daemon else result.stderr == REFUSAL + b'one-shot"}\n'
    if result.returncode != 2 or result.stdout or not refused:
        raise RuntimeError(f"expected extension admission refusal ({result.returncode}): {result.stderr[-512:]!r}")


def _run_checks(binary: Path, evidence: Path) -> tuple[int, int]:
    env = scratch_env(evidence)
    prerequisites = evidence / "prerequisites"
    assembled = capture(
        [sys.executable, "-B", str(ROOT / "tools/v2_oracle/configured_cli_fixture.py"),
         "assemble", "--output", str(prerequisites)],
        cwd=ROOT, timeout=20, max_bytes=16384, env=env,
    )
    if assembled.returncode:
        raise RuntimeError(f"offline fixture assembly failed ({assembled.returncode}): {assembled.stderr[-1024:]!r}")

    args = ["cquery", "//:installed_qualification",
            f"--registry={(prerequisites / 'registry').as_uri()}",
            "--lockfile_mode=off", "--noshow_progress"]

    def invoke(workspace, *, base=None):
        startup = [] if base is None else [f"--output_base={base}"]
        return capture(
            [str(binary), *startup, *args], cwd=workspace,
            timeout=32 if base is None else 43, max_bytes=16384,
            env=env,
        )

    host_input = evidence / "host-input"
    host_input.write_bytes(b"A")
    seen = set()

    def cquery(name, workspace, *, base=None):
        result = invoke(workspace, base=base)
        if result.returncode:
            raise RuntimeError(f"{name} failed ({result.returncode}): {result.stderr[-1024:]!r}")
        if not LABEL.fullmatch(result.stdout):
            raise RuntimeError(f"{name} did not report the qualification target")
        return result.stdout, result.stderr

    one_shot = prepare_workspace(evidence / "one-shot", host_input)
    target, witness = cquery("one-shot", one_shot)
    check_witness("one-shot", witness, b"A", seen)
    with pending_extension(one_shot):
        check_checkpoint(invoke(one_shot), daemon=False)

    workspace = prepare_workspace(evidence / "daemon-workspace", host_input)
    foreign = prepare_workspace(evidence / "other-workspace", host_input)
    base = evidence / "daemon"
    with InstalledDaemon(base, binary) as daemon:
        first, witness = cquery("daemon-first", workspace, base=base)
        check_witness("daemon-first", witness, b"A", seen)
        if first != target:
            raise RuntimeError("retained Cquery changed the one-shot target projection")
        pid = daemon.sample()
        helper = bundled_helper(pid, binary)
        refused = invoke(foreign, base=base)
        error = json.loads(refused.stderr)
        if (refused.returncode != 2 or refused.stdout
                or error.get("runtime_mode") != "daemon"
                or error.get("message") != "managed daemon workspace mismatch"):
            raise RuntimeError("installed daemon accepted a foreign workspace")

        def check_generation():
            daemon.sample()
            if bundled_helper(pid, binary) != helper:
                raise RuntimeError("installed daemon replaced its bundled helper after startup")

        def retained(name, expected):
            current, witness = cquery(name, workspace, base=base)
            check_witness(name, witness, expected, seen)
            check_generation()
            if current != first:
                raise RuntimeError("retained Cquery changed the qualification target projection")

        # Keep the first retry byte-for-byte unchanged, then edit only the sibling Host file.
        retained("unchanged", b"A")
        for name, expected in (("edited", b"B"), ("restored", b"A")):
            host_input.write_bytes(expected)
            retained(name, expected)
        with pending_extension(workspace):
            for _ in range(2):
                check_checkpoint(invoke(workspace, base=base), daemon=True)
                check_generation()
        retained("recovered", b"A")

    base = evidence / "contended"
    with InstalledDaemon(base, binary) as daemon:
        with ThreadPoolExecutor(max_workers=2) as clients:
            pending = [
                clients.submit(cquery, f"contender-{index}", workspace, base=base)
                for index in range(2)
            ]
            for index, request in enumerate(pending):
                current, witness = request.result()
                check_witness(f"contender-{index}", witness, b"A", seen)
                if current != first:
                    raise RuntimeError("contended startup changed the qualification target projection")
        contender_pid = daemon.sample()
    return pid, contender_pid


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("slug", type=Path, help="protected activation-candidate CLI")
    parser.add_argument("--output-parent", type=Path, required=True,
                        help="short protected local parent for disposable qualification files")
    args = parser.parse_args()
    try:
        binary = args.slug.resolve(strict=True)
        if not binary.is_file() or not os.access(binary, os.X_OK):
            raise RuntimeError("qualification requires an executable CLI")
        qualify(binary, args.output_parent.resolve(strict=True))
    except (OSError, RuntimeError, ValueError, subprocess.SubprocessError) as error:
        parser.exit(1, f"Installed launcher qualification failed: {error}\n")


if __name__ == "__main__":
    main()
