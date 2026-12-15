"""Private diagnostic for retained preparation before the rest of a Build."""

import json
from pathlib import Path
import re
import stat
import sys
import time

from tools.v2_oracle_lib.nativelink import _ProbeEntrypoint

from .public_bootstrap import (
    CONFIGURATION_MARKERS, MAX_ACTIONS, MAX_BUILD_LOG, NATIVELINK_SHA256, RELEASE_FLAGS, TARGET,
    WORKER_EXECUTABLE_PINS, _cache_records, _check_stage_boundary,
    _closed_installed_outer, _stage_daemon, _stage_nativelink,
    _stage_with_native_store, _unique_build_fields, identity, observe_installed_stage,
    profile_flags, repository_environment, scratch_env, verified_elf,
)


def _terminal(result):
    lines = result.stderr.splitlines()
    records = [line for line in lines if line.startswith(b'{"error":')]
    if result.stdout or len(records) != 1 or not lines or records[0] != lines[-1]:
        detail = result.stderr[-2048:].decode("utf-8", "replace")
        raise RuntimeError(f"expected one daemon Build error, got exit {result.returncode}: {detail!r}")
    row = json.loads(records[0], object_pairs_hook=_unique_build_fields)
    if (set(row) != {"error", "command", "message", "runtime_mode", "invalidated_files"}
            or row["command"] != "build" or row["runtime_mode"] != "daemon"
            or not isinstance(row["message"], str)
            or type(row["invalidated_files"]) is not int or row["invalidated_files"] < 0):
        raise RuntimeError("invalid daemon Build error receipt")

    message = row["message"]
    if result.returncode == 1 and row["error"] == "action_failed":
        # Build numbers the full plan, including locally completed prerequisites.
        match = re.fullmatch(
            r"Action ([1-9][0-9]{0,9}) for (\S{1,4096}) failed \(exit code 1\)", message,
        )
        if match is not None:
            index_text, owner = match.groups()
            index = int(index_text)
            if index <= MAX_ACTIONS and owner.startswith(("//", "@@")):
                return {
                    "accepted": True, "owner": owner, "action_index": index,
                    "invalidated_files": row["invalidated_files"],
                }
    if result.returncode != 2 or row["error"] != "build_runtime_error":
        raise RuntimeError("unexpected daemon exit for the retained preparation probe")
    return {"accepted": False, "error": row["error"], "message": message[:4096],
            "message_truncated": len(message) > 4096,
            "invalidated_files": row["invalidated_files"]}


def _only_configuration_markers(active):
    for path in active.iterdir():
        if path.name != CONFIGURATION_MARKERS or not stat.S_ISDIR(path.lstat().st_mode):
            raise RuntimeError("the first-action probe unexpectedly published an output")


def _observe_builds(
    custody, *, stage0, stage0_digest, nativelink, python_digest,
    false_image, false_digest, disk_growth, cas_retention_bytes, timeout,
    build, env, clients, report,
):
    stage0, nativelink, false_image = map(Path, (stage0, nativelink, false_image))
    if disk_growth.path != custody.scratch:
        raise ValueError("probe requires the active custody disk guard")
    python = Path(sys.executable).resolve(strict=True)
    running = Path("/proc/self/exe").stat()
    if verified_elf(python, python_digest) != (identity(running), stat.S_IMODE(running.st_mode)):
        raise RuntimeError("probe interpreter differs from the reviewed observer image")
    launch, mode = verified_elf(stage0, stage0_digest)
    native_digest = f"{NATIVELINK_SHA256}/{nativelink.stat().st_size}"
    verified_elf(nativelink, native_digest)
    false_identity, false_mode = verified_elf(false_image, false_digest)
    entrypoint = _ProbeEntrypoint(false_image, false_digest, (*false_identity, false_mode))
    installed = {
        "scope": "installed_outer", "status": "incomplete",
        "launch_digest": stage0_digest, "launch_file_identity": launch, "launch_mode": mode,
    }
    worker = {"scope": "nativelink_worker", "status": "incomplete",
              "nativelink_image_digest": native_digest}
    base = custody.scratch / "s1"
    attempts = []
    with (
        _stage_with_native_store(custody, "stage1") as (active, store),
        _stage_nativelink(nativelink, store, cas_retention_bytes, worker,
                          _probe_entrypoint=entrypoint) as backend,
        _stage_daemon(
            base, stage0, launch,
            observe_installed_stage(
                python, python_digest, WORKER_EXECUTABLE_PINS, custody.checkout,
                stage0, stage0_digest, base, env, launch=(*launch, mode),
                disk_growth=disk_growth,
            ),
            installed,
        ) as (daemon, controller),
    ):
        disk_growth.check()
        output_identity = identity(active.lstat())
        _cache_records(store, [])
        command = [*build, f"--remote_executor={backend.endpoint}", f"--remote_cache={backend.endpoint}"]
        for index in range(clients):
            backend.require_probe_checkpoint(index)
            started = time.monotonic()
            result = controller.run(command, timeout=timeout, max_bytes=MAX_BUILD_LOG)
            row = _terminal(result)
            if index == 0:
                try:
                    generation = controller.sample(daemon)
                except (OSError, RuntimeError) as error:
                    raise RuntimeError(f"Build did not establish an installed daemon: {row}") from error
            _check_stage_boundary(active, output_identity, daemon, generation, controller=controller)
            _only_configuration_markers(active)
            _cache_records(store, [])
            if row["accepted"]:
                row["action_digest"] = backend.require_probe_exit(index + 1)
            row.update(seconds=round(time.monotonic() - started, 2), exit=result.returncode)
            attempts.append(row)
            report("retained_preparation_attempt", client=index + 1, **row)
            if not row["accepted"]:
                break
    disk_growth.check()
    if custody.recovery_required:
        raise RuntimeError("probe did not restore the original output root")
    if verified_elf(false_image, false_digest) != (false_identity, false_mode):
        raise RuntimeError("probe entrypoint identity changed")
    receipt = {
        "launch_digest": stage0_digest, "launch_file_identity": launch, "launch_mode": mode,
        "generation": generation, "output_root_identity": output_identity,
        "false_digest": false_digest, "false_launch": entrypoint.launch,
        "installed_executable_custody": installed, "worker_executable_custody": worker,
        "attempts": attempts, "action_digest_pair": None, "stage10_qualification": False,
    }
    if (not _closed_installed_outer(receipt, len(attempts)) or worker["status"] != "closed"
            or worker.get("verified_probe_exit_1") != sum(row["accepted"] for row in attempts)):
        raise RuntimeError("first-action probe lacks matched executable retirement")
    digests = [row["action_digest"] for row in attempts if row["accepted"]]
    if len(digests) == 2:
        receipt["action_digest_pair"] = digests
    return receipt


def _matched_preparation_pair(attempts):
    if len(attempts) != 2 or not all(row["accepted"] for row in attempts):
        return False
    first, retained = attempts
    return (
        (first["owner"], first["action_index"]) == (retained["owner"], retained["action_index"])
        and first["action_digest"] == retained["action_digest"]
        and retained["invalidated_files"] == 0
    )


def run_retained_preparation(custody, options, *, disk_growth, false_image, false_digest):
    """Use the ordinary production Bootstrap Build clock for both requests."""
    repositories, profile_digest, worker_pin = profile_flags(options.profile)
    receipt = _observe_builds(
        custody, stage0=options.stage0, stage0_digest=options.stage0_digest,
        nativelink=options.nativelink, python_digest=options.installed_executable_custody,
        false_image=false_image, false_digest=false_digest, disk_growth=disk_growth,
        cas_retention_bytes=options.cas_retention_bytes, timeout=options.timeout,
        build=["build", TARGET, *repositories, *RELEASE_FLAGS, "--compilation_mode=opt",
               "--@rules_rust//rust/toolchain/channel=nightly", *repository_environment(options.repo_env)],
        env=scratch_env(custody.scratch), clients=2, report=options.report,
    )
    receipt.update(
        profile_digest=profile_digest, support_worker_pin=worker_pin,
        two_accepted_first_action_failures=_matched_preparation_pair(receipt["attempts"]),
    )
    return receipt


def run_first_action_smoke(custody, *, local_registry, **options):
    """Use the existing reapi-action-cache-hit workspace with one worker call."""
    if not (local_registry / "bazel_registry.json").is_file():
        raise ValueError("first-action smoke requires a staged local registry")
    receipt = _observe_builds(
        custody, clients=1, timeout=60, cas_retention_bytes=16 << 20,
        build=["build", "//pkg:probe", "--lockfile_mode=off", f"--registry={local_registry.as_uri()}"],
        **options,
    )
    attempt, = receipt["attempts"]
    if (not attempt["accepted"] or attempt["action_index"] != 1
            or attempt["owner"] not in ("//pkg:probe", "@@//pkg:probe")):
        raise RuntimeError("tiny probe did not reach the admitted process failure")
    return receipt
