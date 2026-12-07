"""Qualify the ordinary installed CLI through one-shot and retained Cquery."""

import argparse
from concurrent.futures import ThreadPoolExecutor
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
sys.path.insert(0, str(ROOT))

from tools.v2_oracle.installed_daemon_witness import InstalledDaemon
from tools.v2_oracle.scoped_run import scratch_env, supervised_scratch_directory
from tools.v2_oracle_lib.bounded_process import capture

LABEL = re.compile(rb"//:installed_qualification \(slugcfg-v2:[0-9a-f]{64}\)\n")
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
    print(f"Passed one-shot, retained daemon {pid}, and contended daemon {contender_pid}")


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

    def cquery(name, workspace, *, base=None):
        result = invoke(workspace, base=base)
        if result.returncode:
            raise RuntimeError(f"{name} failed ({result.returncode}): {result.stderr[-1024:]!r}")
        if not LABEL.fullmatch(result.stdout):
            raise RuntimeError(f"{name} did not report the qualification target")
        if result.stderr != b"confinement-ok\n":
            raise RuntimeError(f"{name} did not report the expected confinement witness")
        return result.stdout

    one_shot = shutil.copytree(FIXTURE / "workspace", evidence / "one-shot")
    cquery("one-shot", one_shot)

    workspace = shutil.copytree(FIXTURE / "workspace", evidence / "daemon-workspace")
    foreign = shutil.copytree(FIXTURE / "workspace", evidence / "other-workspace")
    base = evidence / "daemon"
    with InstalledDaemon(base, binary) as daemon:
        first = cquery("daemon-first", workspace, base=base)
        pid = daemon.sample()
        helper = bundled_helper(pid, binary)
        refused = invoke(foreign, base=base)
        error = json.loads(refused.stderr)
        if (refused.returncode != 2 or refused.stdout
                or error.get("runtime_mode") != "daemon"
                or error.get("message") != "managed daemon workspace mismatch"):
            raise RuntimeError("installed daemon accepted a foreign workspace")
        second = cquery("daemon-second", workspace, base=base)
        daemon.sample()
        if bundled_helper(pid, binary) != helper:
            raise RuntimeError("installed daemon replaced its bundled helper after startup")
        if second != first:
            raise RuntimeError("retained Cquery changed the qualification target projection")

    base = evidence / "contended"
    with InstalledDaemon(base, binary) as daemon:
        with ThreadPoolExecutor(max_workers=2) as clients:
            pending = [
                clients.submit(cquery, f"contender-{index}", workspace, base=base)
                for index in range(2)
            ]
            if [request.result() for request in pending] != [first, first]:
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
