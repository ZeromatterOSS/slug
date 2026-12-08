"""Measure exact Rust Builds on retained daemons with isolated REAPI stores."""

from __future__ import annotations

import argparse
from contextlib import ExitStack, contextmanager
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from urllib.parse import urlsplit

from tools.v2_oracle import rust_toolchain_fixture
from tools.v2_oracle.installed_daemon_witness import InstalledDaemon
from tools.v2_oracle.rust_toolchain_compare import _cases
from tools.v2_oracle.scoped_run import scratch_env, supervised_scratch_directory
from tools.v2_oracle.startup_compare import _generation, _sha256, _shutdown_bazel
from tools.v2_oracle_lib.bounded_process import capture
from tools.v2_oracle_lib.nativelink import start_nativelink, stop_nativelink

BAZEL_SHA256 = "7668a95db1250f12c40407251e4e203b4ec8bf39bc495d2f485b2d8c99048694"
NATIVELINK_SHA256 = "8e55c324b45920a0732c08527b4ca9e31ddcf34969d990e75ea4dcaac1a443a2"
PROBE_SHA256 = "8f99895144c6f79d9b21e03a4efa67ed0f41ce0019cb35309ffe9dde8ddc9d78"
TARGET = "//pkg:probe"
ACTION_COUNT = 4
REAPI_DIGEST = re.compile(r"[0-9a-f]{64}/[0-9]+")


class QuietMirror(SimpleHTTPRequestHandler):
    def log_message(self, *_args: object) -> None:
        pass


@contextmanager
def offline_mirror(root: Path, inputs: dict):
    data = root / "inputs"
    mirror = data / "mirror"
    paths = {
        file.relative_to(mirror).as_posix(): file.relative_to(data).as_posix()
        for file in mirror.rglob("*") if file.is_file()
    }
    for item in inputs["objects"]:
        if item["kind"] in ("archive", "tool_archive"):
            url = urlsplit(item["source_url"])
            paths[url.netloc + url.path] = item["destination"]

    with ThreadingHTTPServer(("127.0.0.1", 0), partial(QuietMirror, directory=data)) as server:
        rules = root / "downloader"
        rewrite = "".join(
            f"rewrite ^{re.escape(source)}$ http://127.0.0.1:{server.server_port}/{path}\n"
            for source, path in sorted(paths.items())
        )
        rules.write_text(rewrite + "allow 127.0.0.1\nblock *\n", encoding="utf-8")
        worker = threading.Thread(target=server.serve_forever)
        worker.start()
        try:
            yield rules
        finally:
            server.shutdown()
            worker.join()


def _successful(argv: list[str], cwd: Path, env: dict[str, str], timeout: int):
    result = capture(argv, cwd=cwd, env=env, timeout=timeout, max_bytes=128 * 1024)
    if result.returncode:
        raise RuntimeError(
            f"{argv[0]} exited {result.returncode}, "
            f"stdout={result.stdout[:1024]!r}, stderr={result.stderr[-2048:]!r}"
        )
    return result


def _cache_records(root: Path) -> dict[str, str]:
    content = root / "ac" / "content"
    return {
        file.relative_to(content).as_posix(): _sha256(file)
        for file in content.rglob("*") if file.is_file()
    }


def _daemon_peak_rss_kib(pid: int) -> int:
    with Path(f"/proc/{pid}/status").open() as status:
        for line in status:
            label, _, value = line.partition(":")
            if label == "VmHWM":
                size, unit = value.split()
                if unit == "kB":
                    return int(size)
                break
    raise RuntimeError(f"could not read peak RSS for retained daemon {pid}")


def _verify_output(workspace: Path, env: dict[str, str], expected_sha256: str | None) -> str:
    outputs = list((workspace / "bazel-out").glob("*/bin/pkg/probe"))
    if len(outputs) != 1 or not os.access(outputs[0], os.X_OK):
        raise RuntimeError("expected one executable Rust probe")
    actual_sha256 = _sha256(outputs[0])
    if expected_sha256 is not None and actual_sha256 != expected_sha256:
        raise RuntimeError(
            f"Rust probe SHA-256 {actual_sha256} differs from the reference {expected_sha256}"
        )
    result = _successful([str(outputs[0])], workspace, env, timeout=5)
    if result.stdout != b"rules_rust 0.73\n" or result.stderr:
        raise RuntimeError("published Rust probe returned unexpected bytes")
    return actual_sha256


def _verify_evidence(rows: list[dict]) -> None:
    first, repeat = rows
    for phase, row, misses, hits in (
        ("first", first, ACTION_COUNT, 0), ("repeat", repeat, 0, ACTION_COUNT),
    ):
        if (
            not isinstance(row, dict)
            or row.get("success") is not True
            or row.get("runtime_mode") != "daemon"
            or row.get("completed_boundary") != "reapi_native_execution"
            or row.get("direct_local_actions") != 0
            or (row.get("reapi_actions"), row.get("ac_misses"), row.get("ac_hits"))
            != (ACTION_COUNT, misses, hits)
        ):
            raise RuntimeError(f"unexpected Slug action or cache accounting on {phase} Build")
    uploads = first.get("uploaded_digests")
    if not isinstance(uploads, list) or not uploads or repeat.get("uploaded_digests") != []:
        raise RuntimeError("expected uploads on first Build and none on repeat")
    for field in ("action_digests", "materialized_outputs"):
        values = first.get(field)
        if (
            not isinstance(values, list)
            or not values
            or not all(isinstance(value, str) and REAPI_DIGEST.fullmatch(value) for value in values)
            or (field == "action_digests" and not len(values) == len(set(values)) == ACTION_COUNT)
            or values != repeat.get(field)
        ):
            raise RuntimeError(f"Slug {field} differed from the retained Build contract")


def _run_lane(
    tool: str, root: Path, options, inputs: dict, mirror: Path, probe_sha256: str | None
) -> dict:
    workspace = root / "w"
    shutil.copytree(inputs["workspace"], workspace)
    base = root / "o"
    env = dict(scratch_env(root), CC="/usr/bin/gcc", PATH="/bin:/usr/bin:/usr/local/bin")
    repositories = [
        f"--registry={inputs['registry_uri']}", *(f"--distdir={path}" for path in inputs["distdirs"]),
    ]
    cold_case, expected_stdout = _cases()[0]
    with ExitStack() as cleanup:
        if tool == "bazel":
            startup = [
                str(options.bazel), "--ignore_all_rc_files",
                f"--install_base={options.bazel_install_base}", f"--output_base={base}",
            ]
            repositories.extend((
                f"--downloader_config={mirror}", "--repository_cache=", "--color=no",
                "--curses=no", "--generate_json_trace_profile=false",
            ))

            def witness():
                pid = int((base / "server/server.pid.txt").read_text())
                return _generation(pid, options.bazel_install_base / "embedded_tools/jdk/bin/java")

            cleanup.callback(_shutdown_bazel, startup, workspace, env, base)
        else:
            binary = options.slug if tool == "slug" else options.baseline_slug
            daemon = cleanup.enter_context(InstalledDaemon(base, binary))
            startup = [str(binary), f"--output_base={base}"]
            witness = daemon.sample

        prime = _successful([*startup, *cold_case.argv, *repositories], workspace, env, options.timeout)
        if prime.stdout != expected_stdout:
            raise RuntimeError(f"{tool} prime differs from the pinned CrateInfo output")
        generation = witness()
        backend = start_nativelink(options.nativelink, root / "n")
        cleanup.callback(stop_nativelink, backend)
        if _cache_records(backend.root):
            raise RuntimeError("NativeLink action cache was populated before the first Build")
        build = [
            *startup, "build", TARGET, "--lockfile_mode=off",
            "--@rules_rust//rust/toolchain/channel=nightly",
            f"--remote_executor={backend.endpoint}", *repositories,
        ]
        if tool == "bazel":
            build.extend((
                "--spawn_strategy=remote", "--noremote_local_fallback",
                "--remote_download_outputs=toplevel", f"--remote_cache={backend.endpoint}",
            ))

        elapsed = []
        recorded = None
        evidence = []
        for phase in ("first", "repeat"):
            start = time.monotonic_ns()
            result = _successful(build, workspace, env, options.timeout)
            elapsed.append(time.monotonic_ns() - start)
            if witness() != generation:
                raise RuntimeError(f"{tool} restarted its daemon during {phase} Build")
            try:
                probe_sha256 = _verify_output(workspace, env, probe_sha256)
            except RuntimeError as error:
                raise RuntimeError(f"{tool} {phase} Build: {error}") from error
            observed = _cache_records(backend.root)
            if len(observed) != ACTION_COUNT or (recorded is not None and observed != recorded):
                raise RuntimeError(f"{tool} {phase} Build failed the stable action cache check")
            recorded = observed
            if tool != "bazel":
                evidence.append(json.loads(result.stderr))
        if evidence:
            _verify_evidence(evidence)
        pid = generation[0] if tool == "bazel" else generation
        return {
            "tool": tool, "generation": generation, "ns": elapsed,
            "probe_sha256": probe_sha256,
            "daemon_peak_rss_kib": _daemon_peak_rss_kib(pid),
        }


def _compare(options) -> dict:
    control = "bazel" if options.bazel else "baseline_slug"
    paths = {"slug": options.slug, control: getattr(options, control), "nativelink": options.nativelink}
    hashes = {name: _sha256(path) for name, path in paths.items()}
    if hashes["nativelink"] != NATIVELINK_SHA256 or (
        options.bazel and hashes["bazel"] != BAZEL_SHA256
    ):
        raise ValueError("comparison requires the pinned Bazel and NativeLink binaries")
    # Use the first pinned Bazel control as the current host's exact output
    # oracle. A Slug-only comparison requires the previously recorded digest.
    probe_sha256 = None if options.bazel else PROBE_SHA256
    cases = []
    with supervised_scratch_directory(options.scratch_dir, options.min_free_bytes) as root:
        inputs = rust_toolchain_fixture.assemble(options.cache_root, root / "inputs", variant="pinned-sha")
        with offline_mirror(root, inputs) as mirror:
            for tool in (control, "slug", "slug", control):
                with tempfile.TemporaryDirectory(prefix="l-", dir=root) as directory:
                    row = _run_lane(tool, Path(directory), options, inputs, mirror, probe_sha256)
                    if probe_sha256 is None:
                        probe_sha256 = row["probe_sha256"]
                    cases.append(row)
    return {
        "columns": ["first_ns", "repeat_ns"],
        "sha256": hashes,
        "inventory_sha256": inputs["variant_inventory_sha256"],
        "probe_sha256": probe_sha256,
        "lanes": cases,
        "ratios": [
            [slug / reference for slug, reference in zip(candidate["ns"], prior["ns"], strict=True)]
            for prior, candidate in ((cases[0], cases[1]), (cases[3], cases[2]))
        ],
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--slug", type=Path, required=True, help="protected installed Slug image")
    control = parser.add_mutually_exclusive_group(required=True)
    control.add_argument("--bazel", type=Path, help="pinned Bazel 9.2.0 executable")
    control.add_argument("--baseline-slug", type=Path, help="protected installed Slug control image")
    parser.add_argument("--bazel-install-base", type=Path, help="existing Bazel installation with JDK")
    parser.add_argument("--nativelink", type=Path, required=True, help="pinned NativeLink 1.7.1")
    parser.add_argument("--cache-root", type=Path, required=True, help="pinned archive CAS sha256 directory")
    parser.add_argument("--scratch-dir", type=Path, required=True, help="parent of the disposable run root")
    parser.add_argument("--min-free-bytes", type=int, default=8 * 1024**3)
    parser.add_argument("--timeout", type=int, default=45, help="deadline per CLI command in seconds")
    options = parser.parse_args()
    if bool(options.bazel) != bool(options.bazel_install_base):
        parser.error("use --bazel and --bazel-install-base together")
    if options.timeout <= 0 or options.min_free_bytes < 0:
        parser.error("timeout must be positive and free bytes nonnegative")
    try:
        for name, value in vars(options).items():
            if isinstance(value, Path):
                setattr(options, name, value.resolve(strict=True))
        if options.bazel and not (options.bazel_install_base / "embedded_tools/jdk/bin/java").is_file():
            raise ValueError("Bazel installation must contain its embedded JDK")
        print(json.dumps(_compare(options)))
        return 0
    except (OSError, ValueError, TypeError, KeyError, RuntimeError, subprocess.TimeoutExpired) as error:
        print(f"Retained Rust Build comparison failed: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
