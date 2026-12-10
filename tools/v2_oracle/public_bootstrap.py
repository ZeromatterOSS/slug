"""Compare public bootstrap builds using two cold stores and a retained replay.

Run as `python -m tools.v2_oracle.public_bootstrap`. Supply the approved Stage 0
profile and keep its local inputs available through both builds. Graph checks
compare the exact projections from the public Slug commands.
"""
from __future__ import annotations

import argparse
from contextlib import ExitStack, contextmanager
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import time

from tools.v2_oracle_lib.bounded_process import capture
from tools.v2_oracle_lib.manifest import collect_manifest
from tools.v2_oracle_lib.nativelink import start_nativelink, stop_nativelink

from .bootstrap_profile import RELEASE_FLAGS
from .installed_daemon_witness import InstalledDaemon
from .output_custody import checkout_output_scratch
from .rust_build_compare import NATIVELINK_SHA256, _cache_records
from .scoped_run import REPO_ROOT, scratch_env


TARGET = "//app/slug_cli_v2:slug"
WORKER_ABI = "slug-native-support-abi=linux-x86_64-v1"
DIGEST = re.compile(r"[0-9a-f]{64}/[1-9][0-9]{0,18}")
OUTPUT = re.compile(r"bazel-out/[A-Za-z0-9_.-]+/bin/app/slug_cli_v2/slug")
MAX_BUILD_LOG = 8 << 20
MAX_GRAPH_LOG = 64 << 20
GRAPH_TIMEOUT = 1300


def repository_environment(entries):
    names = set()
    argv = []
    for value in entries:
        name, equals, contents = value.partition("=")
        if (not equals or not contents or "\0" in value
                or not re.fullmatch(r"[A-Za-z_][A-Za-z_0-9]*", name)
                or name in names):
            raise ValueError("repository overrides must be unique reviewed NAME=VALUE rows")
        names.add(name)
        argv.append(f"--repo_env={value}")
    if not argv:
        raise ValueError("supply the reviewed repository environment explicitly")
    return argv


def identity(info):
    return info.st_dev, info.st_ino


def verified_elf(path, expected):
    if not isinstance(expected, str) or not DIGEST.fullmatch(expected):
        raise ValueError("expected an explicit REAPI image digest")
    if path.resolve(strict=True) != path:
        raise ValueError("expected a canonical regular executable path")
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as stream:
        info = os.fstat(stream.fileno())
        if not stat.S_ISREG(info.st_mode) or not info.st_mode & 0o111:
            raise ValueError("expected a regular executable")
        header = stream.read(20)
        if (header[:7] != b"\x7fELF\x02\x01\x01"
                or header[16:20] not in (b"\x02\x00\x3e\x00", b"\x03\x00\x3e\x00")):
            raise ValueError("expected one executable Linux x86-64 ELF")
        expected_hash, size = expected.split("/")
        if not 0 < info.st_size == int(size) <= 1 << 30:
            raise ValueError("executable size differs from its reviewed receipt")
        stream.seek(0)
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
        end = os.fstat(stream.fileno())
    if digest != expected_hash or (
        info.st_mtime_ns, info.st_ctime_ns, info.st_size, info.st_mode
    ) != (
        end.st_mtime_ns, end.st_ctime_ns, end.st_size, end.st_mode
    ) or identity(path.lstat()) != identity(info):
        raise ValueError("executable bytes or identity differ from the receipt")
    return identity(info), stat.S_IMODE(info.st_mode)


def profile_flags(path):
    with path.open("rb") as stream:
        data = stream.read(64 * 1024 + 1)
    if len(data) > 64 * 1024:
        raise ValueError("Stage 0 profile exceeds its byte bound")
    profile = json.loads(data)
    repositories = profile["repository_flags"]
    if (profile["release_flags"] != list(RELEASE_FLAGS) or not isinstance(repositories, list)
            or not 5 <= len(repositories) <= 64
            or any(not isinstance(flag, str) or "\0" in flag or len(flag) > 4096
                   or (flag != "--lockfile_mode=off" and not flag.startswith((
                       "--registry=file:///", "--distdir=/", "--repository_cache=/",
                   ))) for flag in repositories)
            or len(set(repositories)) != len(repositories)
            or "--lockfile_mode=off" not in repositories
            or sum(flag.startswith("--registry=") for flag in repositories) != 2
            or sum(flag.startswith("--repository_cache=") for flag in repositories) != 1
            or not any(flag.startswith("--distdir=") for flag in repositories)):
        raise ValueError("use the reviewed local Stage 0 registry profile")
    worker = profile["worker_reapi_digest"]
    if not isinstance(worker, str) or not DIGEST.fullmatch(worker):
        raise ValueError("Stage 0 profile has no exact worker pin")
    return repositories, hashlib.sha256(data).hexdigest(), worker


def build_receipt(result, warm):
    if result.returncode:
        raise RuntimeError(f"public Build exited {result.returncode}, stderr tail {result.stderr[-3072:]!r}")
    lines = [line for line in result.stderr.splitlines()
             if line.startswith(b'{"success":true,"command":"build",')]
    if len(lines) != 1:
        raise RuntimeError("expected one public Build success receipt")
    row = json.loads(lines[0])
    receipt = row["bootstrap_receipt"]
    if reason := receipt.get("incomplete"):
        raise RuntimeError(f"public Build returned an incomplete bootstrap receipt: {reason}")
    count = receipt.get("planned_actions")
    actions = row["action_digests"]
    hits = receipt.get("cache_hits_by_action")
    if (receipt.get("version") != 1 or type(count) is not int or not 0 < count <= 4096
            or row["runtime_mode"] != "daemon" or row["completed_boundary"] != "reapi_native_execution"
            or (row["reapi_actions"], row["direct_local_actions"], row["ac_hits"], row["ac_misses"])
            != (count, 0, count if warm else 0, 0 if warm else count)
            or not isinstance(actions, list) or len(actions) != count
            or not all(isinstance(action, str) and DIGEST.fullmatch(action) for action in actions)
            or not isinstance(hits, list) or len(hits) != count or any(hit is not warm for hit in hits)):
        raise RuntimeError("public Build does not prove the requested cache disposition for every action")
    output = receipt["published_output"]
    path = output["path"]
    if (output.get("kind") != "file" or output.get("owner") != f"@@{TARGET}"
            or output.get("wire_executable") is not True
            or not isinstance(path, str) or not OUTPUT.fullmatch(path)
            or path.split("/")[1] in (".", "..")
            or type(output["producer"]) is not int or not 0 <= output["producer"] < count
            or row["materialized_outputs"] != [output["digest"]]):
        raise RuntimeError("public Build does not attest the selected Slug executable")
    return actions, output


def _json_digest(value):
    return hashlib.sha256(json.dumps(value, sort_keys=True, separators=(",", ":")).encode()).hexdigest()


def _build_digests(actions, output):
    return {
        "action_order_sha256": _json_digest(actions),
        "manifest_sha256": output["manifest_sha256"],
        "publication_sha256": _json_digest(output),
        "executable_digest": output["digest"],
    }


def _report_checkpoint(phase, **fields):
    print(json.dumps({"phase": phase, **fields}, sort_keys=True), file=sys.stderr, flush=True)


def publication(active, received):
    path = active / received["path"].partition("/")[2]
    image, mode = verified_elf(path, received["digest"])
    manifest = [
        entry for entry in collect_manifest(active)
        if entry["path"].partition("/")[0] != ".slug-configurations"
    ]
    return (path, image), {
        **received, "mode": mode, "manifest_entries": len(manifest),
        "manifest_sha256": _json_digest(manifest),
    }


def graph_capture(run, repositories, configured, *, stage, report):
    # Byte-exact same-tool graph projections. Do not rewrite path/configuration
    # tokens or claim cross-tool typed normalization from text.
    dependency = f"deps({TARGET})"
    cases = (
        ("query", [dependency, "--output=graph", "--nograph:factored", *repositories,
                   *(flag for flag in configured if flag.startswith("--repo_env="))]),
        ("cquery", [dependency, "--output=graph", "--noimplicit_deps", "--nograph:factored", *configured]),
        ("aquery", [dependency, "--output=text", "--include_file_write_contents", *configured]),
    )
    evidence = {}
    for verb, flags in cases:
        try:
            result = run([verb, *flags], MAX_GRAPH_LOG)
        except (RuntimeError, subprocess.TimeoutExpired) as error:
            row = {"error": type(error).__name__}
        else:
            if result.returncode or not result.stdout:
                row = {"exit": result.returncode, "stderr_tail": repr(result.stderr[-512:])}
            else:
                row = {"bytes": len(result.stdout), "sha256": hashlib.sha256(result.stdout).hexdigest()}
        evidence[verb] = row
        report("public_bootstrap_graph", stage=stage, verb=verb, evidence=row)
    return evidence


@contextmanager
def _stage_with_native_store(custody, name):
    storage = tempfile.TemporaryDirectory(prefix="n-", dir=custody.scratch, delete=False)
    try:
        with storage as directory, custody.stage(name) as active:
            yield active, Path(directory)
    finally:
        # The stage waits for its writers before restoring the original output.
        # An uncertain restoration keeps the store in the recovery scratch.
        if not custody.recovery_required:
            storage.cleanup()


def run_stages(custody, options):
    repositories, profile_digest, worker = profile_flags(options.profile)
    repo_env = repository_environment(options.repo_env)
    configured = [*repositories, *RELEASE_FLAGS, "--compilation_mode=opt",
                  "--@rules_rust//rust/toolchain/channel=nightly", *repo_env]
    report = getattr(options, "report", _report_checkpoint)
    verify_parameters = getattr(options, "verify_parameters", None)
    stage0 = options.stage0.absolute()
    nativelink = options.nativelink.resolve(strict=True)
    size = nativelink.stat().st_size
    verified_elf(nativelink, f"{NATIVELINK_SHA256}/{size}")
    scratch, workspace = custody.scratch, custody.checkout
    env = scratch_env(scratch)
    initial_free = shutil.disk_usage(scratch).free
    stage_identity = {}
    rows = {}
    graph_matches = {}
    binary, expected = stage0, options.stage0_digest

    for number in (1, 2):
        name = f"stage{number}"
        launch_identity, launch_mode = verified_elf(binary, expected)
        with _stage_with_native_store(custody, name) as (active, backend_root), ExitStack() as cleanup:
            stage_identity[name] = identity(active.stat())
            if number == 2 and stage_identity["stage1"] == stage_identity["stage2"]:
                raise RuntimeError("the cold stages used the same physical output root")
            backend = start_nativelink(
                nativelink, backend_root, (WORKER_ABI,),
                cas_retention_bytes=options.cas_retention_bytes, active_input_leases=True,
            )
            cleanup.callback(stop_nativelink, backend)
            if _cache_records(backend.root):
                raise RuntimeError("cold stage found preexisting action-cache records")
            base = scratch / f"s{number}"
            daemon = cleanup.enter_context(InstalledDaemon(base, binary))
            if daemon.binary != launch_identity:
                raise RuntimeError("managed daemon image differs from the verified launch ELF")
            command = [str(binary), f"--output_base={base}"]

            def run(args, limit):
                remaining = options.disk_growth_bytes - max(0, initial_free - shutil.disk_usage(scratch).free)
                if remaining <= 0:
                    raise RuntimeError("public bootstrap scratch growth exceeded its allowance")
                timeout = options.timeout if args[0] == "build" else GRAPH_TIMEOUT
                return capture([*command, *args], cwd=workspace, env=env, timeout=timeout,
                               max_bytes=limit, disk_growth=(scratch, remaining))

            build = ["build", TARGET, *configured, f"--remote_executor={backend.endpoint}",
                     f"--remote_cache={backend.endpoint}"]
            report("public_bootstrap_cold_build_started", stage=name, launch_digest=expected)
            started = time.monotonic()
            actions, receipt = build_receipt(run(build, MAX_BUILD_LOG), warm=False)
            cold_seconds = round(time.monotonic() - started, 2)
            generation = daemon.sample()
            (published, image), output = publication(active, receipt)
            cache = _cache_records(backend.root)
            if len(cache) != len(actions):
                raise RuntimeError("each cold Build action must have one retained action-cache record")
            cold_digests = _build_digests(actions, output)
            report("public_bootstrap_cold_build_passed", stage=name, actions=len(actions),
                   output=output, seconds=cold_seconds, action_order_sha256=cold_digests["action_order_sha256"])
            parameter = None
            if verify_parameters is not None:
                try:
                    parameter = verify_parameters(
                        scratch, workspace, env, backend.endpoint,
                        actions[receipt["producer"]], receipt["path"],
                    )
                except (OSError, RuntimeError, ValueError, subprocess.SubprocessError) as error:
                    parameter = {"error": str(error)[-1200:]}
                report("public_bootstrap_rustc_parameter", stage=name, receipt=parameter)
            graphs = graph_capture(run, repositories, configured, stage=name, report=report)
            if daemon.sample() != generation:
                raise RuntimeError("installed daemon generation changed after graph capture")
            if number == 2:
                for verb, first in rows["stage1"]["graphs"].items():
                    second = graphs[verb]
                    graph_matches[verb] = "sha256" in first and first == second
                    if not graph_matches[verb]:
                        report("public_bootstrap_graph_mismatch", verb=verb,
                               stage1_sha256=first.get("sha256"), stage2_sha256=second.get("sha256"))
                if actions != first_actions or output != rows["stage1"]["output"]:
                    report("public_bootstrap_cold_build_mismatch",
                           stage1=first_cold_digests, stage2=cold_digests)
                    raise RuntimeError("cold Stage 2 action order or output manifest differs from Stage 1")
                if (identity(active.stat()) != stage_identity[name] or verified_elf(
                    published, receipt["digest"],
                )[0] != image):
                    raise RuntimeError("Stage 2 publication changed before the retained replay")
                report("public_bootstrap_warm_build_started", stage=name, **cold_digests)
                published.unlink()
                started = time.monotonic()
                hit_actions, hit_receipt = build_receipt(run(build, MAX_BUILD_LOG), warm=True)
                warm_seconds = round(time.monotonic() - started, 2)
                _, hit_output = publication(active, hit_receipt)
                warm_digests = _build_digests(hit_actions, hit_output)
                report("public_bootstrap_warm_build_observed", stage=name,
                       actions=len(hit_actions), **warm_digests)
                if daemon.sample() != generation:
                    raise RuntimeError("installed daemon generation changed after the retained replay")
                if hit_actions != actions or hit_output != output:
                    report("public_bootstrap_warm_build_mismatch", cold=cold_digests, warm=warm_digests)
                    raise RuntimeError("retained Stage 2 replay changed action identity or output")
                warm_cache = _cache_records(backend.root)
                if warm_cache != cache:
                    report("public_bootstrap_warm_cache_mismatch",
                           cold_sha256=_json_digest(cache), warm_sha256=_json_digest(warm_cache))
                    raise RuntimeError("retained Stage 2 replay changed the action cache")
                report("public_bootstrap_warm_build_passed", stage=name,
                       hits=len(hit_actions), seconds=warm_seconds)
            rows[name] = {
                "launch_digest": expected, "launch_mode": launch_mode, "generation": generation,
                "launch_file_identity": launch_identity, "output_root_identity": stage_identity[name],
                "cold_actions": len(actions), "output": output, "graphs": graphs,
                "rustc_parameter": parameter,
                "retained_hits": len(actions) if number == 2 else 0,
            }
        if number == 1:
            parked = scratch / "stage1-outputs"
            if identity(parked.stat()) != stage_identity[name]:
                raise RuntimeError("Stage 1 output was not parked with its original identity")
            binary, expected = parked / published.relative_to(active), receipt["digest"]
            if verified_elf(binary, expected)[0] != image:
                raise RuntimeError("parked Stage 1 executable differs from its public Build receipt")
            first_actions = actions
            first_cold_digests = cold_digests
    if verify_parameters is not None:
        first = rows["stage1"]["rustc_parameter"]
        graph_matches["rustc_parameter"] = (
            isinstance(first, dict) and "digest" in first and first == rows["stage2"]["rustc_parameter"]
        )
    return {"profile_sha256": profile_digest, "worker_pin": worker,
            "stages": rows, "graph_matches": graph_matches}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--stage0", type=Path, required=True)
    parser.add_argument("--stage0-digest", required=True, help="reviewed SHA-256/size")
    parser.add_argument("--profile", type=Path, required=True, help="approved Stage 0 profile receipt")
    parser.add_argument("--nativelink", type=Path, required=True)
    parser.add_argument("--repo-env", action="append", required=True, metavar="NAME=VALUE",
                        help="reviewed repository environment override, repeated as needed")
    parser.add_argument("--scratch-parent", type=Path, required=True)
    parser.add_argument("--timeout", type=int, default=7000, help="Build capture deadline in seconds")
    parser.add_argument("--cas-retention-bytes", type=int, default=3 << 30)
    parser.add_argument("--disk-growth-bytes", type=int, default=8 << 30)
    options = parser.parse_args()
    if min(options.timeout, options.cas_retention_bytes, options.disk_growth_bytes) <= 0:
        parser.error("all resource limits must be positive")
    try:
        with checkout_output_scratch(REPO_ROOT, options.scratch_parent, options.disk_growth_bytes) as custody:
            result = run_stages(custody, options)
    except (OSError, ValueError, KeyError, TypeError, RuntimeError, subprocess.SubprocessError) as error:
        parser.exit(1, f"Public bootstrap failed: {error}\n")
    print(json.dumps(result, sort_keys=True))
    return 0 if all(result["graph_matches"].values()) else 2


if __name__ == "__main__":
    raise SystemExit(main())
