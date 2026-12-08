"""Compare a one-target Query with fresh and retained runtimes on Linux."""

from __future__ import annotations

import argparse
from collections.abc import Callable
from contextlib import ExitStack
import hashlib
import json
import os
from pathlib import Path
import signal
import statistics
import tempfile
import time

from tools.v2_oracle.installed_daemon_witness import InstalledDaemon
from tools.v2_oracle.scoped_run import scratch_env, supervised_scratch_directory
from tools.v2_oracle_lib.bounded_process import capture

TOOLS = ("zabel", "bazel", "slug-daemon", "slug-one-shot")
TARGET = "//:probe"
OUTPUT = "--output=label"
QUERY = ("query", TARGET, OUTPUT)
EXPECTED = b"//:probe\n"
ROUNDS = 8


def _sha256(path: Path) -> str:
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def _process_start_time(pid: int) -> int:
    fields = Path(f"/proc/{pid}/stat").read_text().rsplit(") ", 1)[1].split()
    return int(fields[19])  # Linux /proc/stat starttime, after pid and comm.


def _generation(pid: int, binary: Path) -> tuple[int, int]:
    if not Path(f"/proc/{pid}/exe").samefile(binary):
        raise RuntimeError(f"unexpected daemon executable at PID {pid}")
    return pid, _process_start_time(pid)


def _shutdown_bazel(
    startup: list[str], workspace: Path, env: dict[str, str], output_base: Path
) -> None:
    server = output_base / "server"
    try:
        pid = int((server / "server.pid.txt").read_text())
    except FileNotFoundError:
        return
    try:
        pidfd = os.pidfd_open(pid)
    except ProcessLookupError:
        return

    def reap(_signal: int, _frame: object) -> None:
        try:
            os.waitid(os.P_PIDFD, pidfd, os.WEXITED | os.WNOHANG)
        except ChildProcessError:
            pass

    try:
        try:
            start_time = _process_start_time(pid)
        except FileNotFoundError:
            return
        if start_time != int((server / "server.starttime").read_text()):
            raise RuntimeError("Bazel shutdown PID no longer matches its launch")

        # Bazel waits for /proc to lose this PID. The scratch subreaper owns
        # the detached Java child, so reap it while the launcher is waiting.
        previous = signal.signal(signal.SIGCHLD, reap)
        try:
            reap(signal.SIGCHLD, None)
            result = capture([*startup, "shutdown"], cwd=workspace, timeout=15, env=env)
        finally:
            signal.signal(signal.SIGCHLD, previous)
    finally:
        os.close(pidfd)
    if result.returncode:
        raise RuntimeError(f"Bazel shutdown failed: {result.stderr[-2048:]!r}")


def _measure(command: list[str], workspace: Path, env: dict[str, str]) -> int:
    started = time.monotonic_ns()
    result = capture(command, cwd=workspace, timeout=30, env=env)
    elapsed = time.monotonic_ns() - started
    if result.returncode or result.stdout != EXPECTED:
        raise RuntimeError(
            f"{command[0]} exited {result.returncode}, "
            f"stdout={result.stdout[:2048]!r}, stderr={result.stderr[:2048]!r}"
        )
    return elapsed


def _pair(tool: str, options: argparse.Namespace, scratch: Path) -> tuple[int, int, tuple[int, int] | None]:
    with tempfile.TemporaryDirectory(prefix="p-", dir=scratch) as temp:
        root = Path(temp)
        workspace = root / "w"
        home = root / "h"
        workspace.mkdir()
        home.mkdir()
        (workspace / "MODULE.bazel").write_text('module(name = "startup_probe")\n')
        (workspace / "BUILD.bazel").write_text('filegroup(name = "probe")\n')
        env = dict(scratch_env(root), HOME=str(home), LC_ALL="C")
        base = root / "o"
        registry = f"--registry={options.registry.as_uri()}"
        bzlmod = ["--lockfile_mode=off", registry]

        with ExitStack() as cleanup:
            witness: Callable[[], tuple[int, int]] | None = None
            if tool == "bazel":
                downloader = root / "offline"
                downloader.write_text("block *\n")
                startup = [str(options.bazel), "--ignore_all_rc_files",
                           f"--install_base={options.bazel_install_base}", f"--output_base={base}"]
                cleanup.callback(_shutdown_bazel, startup, workspace, env, base)
                command = [*startup, *QUERY, *bzlmod, f"--downloader_config={downloader}",
                           "--color=no", "--curses=no", "--noshow_progress",
                           "--generate_json_trace_profile=false"]

                def bazel_witness() -> tuple[int, int]:
                    pid = int((base / "server/server.pid.txt").read_text())
                    return _generation(pid, options.bazel_install_base / "embedded_tools/jdk/bin/java")

                witness = bazel_witness
            elif tool == "slug-daemon":
                peer = cleanup.enter_context(InstalledDaemon(base, options.slug))
                command = [str(options.slug), f"--output_base={base}", *QUERY, registry]

                def slug_witness() -> tuple[int, int]:
                    return _generation(peer.sample(), options.slug)

                witness = slug_witness
            elif tool == "zabel":
                command = [str(options.zabel), "--ignore_all_rc_files", "query", *bzlmod,
                           OUTPUT, TARGET, "--workspace", str(workspace)]
            else:
                command = [str(options.slug), *QUERY, registry]

            first = _measure(command, workspace, env)
            generation = witness() if witness else None
            second = _measure(command, workspace, env)
            if witness and witness() != generation:
                raise RuntimeError(f"{tool} daemon restarted between queries")
            return first, second, generation


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ("slug", "bazel", "zabel", "scratch-dir"):
        parser.add_argument(f"--{arg}", type=Path, required=True)
    parser.add_argument("--bazel-install-base", type=Path, required=True,
                        help="preinstalled Bazel distribution with its embedded JDK")
    parser.add_argument("--registry", type=Path, required=True,
                        help="local registry covering both Bazel and Zabel built-in modules")
    options = parser.parse_args()
    for name, path in vars(options).items():
        setattr(options, name, path.resolve(strict=True))
    if not (options.bazel_install_base / "embedded_tools/jdk/bin/java").is_file():
        parser.error("--bazel-install-base must contain the embedded JDK")
    image_hashes = {
        name: _sha256(getattr(options, name)) for name in ("bazel", "slug", "zabel")
    }

    samples = {tool: [] for tool in TOOLS}
    with supervised_scratch_directory(options.scratch_dir) as scratch:
        for tool in TOOLS:
            _pair(tool, options, scratch)  # Verify the fixture and warm executable pages.
        for start in range(ROUNDS):
            offset = start % len(TOOLS)
            for tool in TOOLS[offset:] + TOOLS[:offset]:
                samples[tool].append(_pair(tool, options, scratch))
    for tool in ("bazel", "slug-daemon"):
        if len({row[2] for row in samples[tool]}) != ROUNDS:
            raise RuntimeError(f"fresh {tool} lanes reused a daemon")
    summary = {
        tool: [[min(column), statistics.median(column), max(column)]
               for column in list(zip(*rows))[:2]]
        for tool, rows in samples.items()
    }
    print(json.dumps({
        "sha256": image_hashes,
        "query": QUERY,
        "expected_stdout": EXPECTED.decode(),
        "columns": ["first_ns", "second_ns", "[daemon_pid, start_tick] or null"],
        "summary_columns": ["min_ns", "median_ns", "max_ns"],
        "summary": summary,
        "samples": samples,
    }, separators=(",", ":")))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
