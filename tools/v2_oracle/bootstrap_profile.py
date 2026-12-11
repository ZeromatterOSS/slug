"""Stage a reviewed Slug bootstrap profile inside an existing private scratch root."""
from __future__ import annotations

import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat


# Pinned by MODULE.bazel.lock and the Rust fixture's native-inputs.json.
PLATFORMS = Path("modules/platforms/1.1.0")
MODULE_SHA = "1c0c09f5bdcf4b3f924720d2478a3711cb39f4977019ca5988685e5b7e18b3d2"
SOURCE_SHA = "fcf351c47596c939140ab0d333dfdd08ed1ea6ce33c2fe70c12493a301cf1344"
ARCHIVE_SHA = "dbad4a23abcca6171e47b79edc53bd6a41067a3b75f9e8b104656b459ff25046"
ARCHIVE = "platforms-1.1.0.tar.gz"
ARCHIVE_URL = f"https://github.com/bazelbuild/platforms/releases/download/1.1.0/{ARCHIVE}"
PACKAGE = "slug_bootstrap_profile"
CLI = "//app/slug_cli_v2"
RELEASE_FLAGS = (
    f"--{CLI}:bootstrap_release=true",
    f"--{CLI}:bootstrap_admission=@platforms//{PACKAGE}:admission.tsv",
    f"--{CLI}:bootstrap_worker_pin=@platforms//{PACKAGE}:worker.digest",
    # Rustix uses the compiler probe's exit status. Its metadata embeds worker paths.
    # Keep the pinned rules_rust defaults and prune the probe before capturing OUT_DIR.
    "--@rules_rust//cargo/settings:out_dir_volatile_file_basenames="
    "config.log,config.log.old,config.status,Makefile,Makefile.config,config.cache,commit_hash,"
    "rustix_test_can_compile",
)
WORKER_PIN = re.compile(rb"[0-9a-f]{64}/([1-9][0-9]{0,6})\n?")
DISTDIR = re.compile(r"flat-distdir(?:-([1-9][0-9]*))?")


def read_file(path: Path, limit: int) -> bytes:
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC)
    with os.fdopen(fd, "rb") as stream:
        before = os.fstat(stream.fileno())
        if not stat.S_ISREG(before.st_mode) or not 0 < before.st_size <= limit:
            raise ValueError(f"invalid file kind or size at {path}")
        data = stream.read(limit + 1)
        after = os.fstat(stream.fileno())
    if len(data) != before.st_size or (before.st_size, before.st_mtime_ns, before.st_ctime_ns) != (
        after.st_size, after.st_mtime_ns, after.st_ctime_ns,
    ):
        raise ValueError(f"file changed while reading {path}")
    return data


def pinned(path: Path, size: int, expected: str) -> bytes:
    data = read_file(path, size)
    if len(data) != size or hashlib.sha256(data).hexdigest() != expected:
        raise ValueError(f"pinned platforms object differs at {path}")
    return data


def sri(data: bytes) -> str:
    return "sha256-" + base64.b64encode(hashlib.sha256(data).digest()).decode("ascii")


def profile_data(admission: bytes, admission_sha256: str, pin: bytes) -> dict[str, bytes]:
    if hashlib.sha256(admission).hexdigest() != admission_sha256:
        raise ValueError("admission differs from its reviewed SHA-256")
    header = admission.decode("utf-8").partition("\n")[0].removesuffix("\r")
    if header != "slug-cquery-admission-v1":
        raise ValueError("invalid installed admission header")
    match = WORKER_PIN.fullmatch(pin)
    if match is None or not 64 <= int(match[1]) <= 2 * 1024 * 1024:
        raise ValueError("worker pin must be a bounded lowercase REAPI digest")
    return {
        "BUILD.bazel": b'exports_files(["admission.tsv", "worker.digest"])\n',
        "admission.tsv": admission,
        "worker.digest": pin,
    }


def base_inputs(staged: Path) -> tuple[Path, list[Path], bytes, dict]:
    registry = staged / "registry"
    metadata = registry / PLATFORMS
    module = pinned(metadata / "MODULE.bazel", 416, MODULE_SHA)
    source = json.loads(pinned(metadata / "source.json", 176, SOURCE_SHA))
    archive = pinned(staged / "flat-distdir" / ARCHIVE, 8295, ARCHIVE_SHA)
    if source != {"url": ARCHIVE_URL, "integrity": sri(archive)}:
        raise ValueError("platforms source metadata does not describe the pinned archive")
    groups = []
    for path in staged.iterdir():
        if match := DISTDIR.fullmatch(path.name):
            if path.is_symlink() or not path.is_dir():
                raise ValueError(f"invalid staged distdir {path}")
            groups.append((int(match[1] or "0"), path))
    return registry, [path for _, path in sorted(groups)], module, source


def stage_profile(scratch: Path, staged: Path, admission: Path, admission_sha256: str,
                  worker_pin: Path) -> dict:
    scratch = scratch.resolve(strict=True)
    info = scratch.stat()
    if not stat.S_ISDIR(info.st_mode) or info.st_uid != os.geteuid() or info.st_mode & 0o077:
        raise ValueError("supply an existing private scratch root owned by this user")
    staged = staged.resolve(strict=True)
    base_registry, base_distdirs, module, source = base_inputs(staged)
    profile = profile_data(
        read_file(admission, 64 * 1024), admission_sha256, read_file(worker_pin, 85),
    )

    registry = scratch / "stage0-profile-registry"
    cache = scratch / "stage0-repository-cache"
    if cache.is_symlink() or (cache.exists() and not cache.is_dir()):
        raise ValueError("Stage 0 repository cache must be a scratch-owned directory")

    metadata = registry / PLATFORMS
    overlay = metadata / "overlay" / PACKAGE
    source["overlay"] = {f"{PACKAGE}/{name}": sri(body) for name, body in profile.items()}
    registry.mkdir(mode=0o700)
    try:
        overlay.mkdir(parents=True)
        (registry / "bazel_registry.json").write_bytes(b"{}\n")
        (metadata / "MODULE.bazel").write_bytes(module)
        (metadata / "source.json").write_text(
            json.dumps(source, sort_keys=True, separators=(",", ":")) + "\n", encoding="ascii",
        )
        for name, body in profile.items():
            (overlay / name).write_bytes(body)
    except BaseException:
        shutil.rmtree(registry)
        raise

    return {
        "repository_flags": [
            "--lockfile_mode=off", f"--repository_cache={cache}",
            f"--registry={registry.as_uri()}/", f"--registry={base_registry.as_uri()}/",
            *(f"--distdir={path}" for path in [overlay, metadata, *base_distdirs]),
        ],
        "release_flags": list(RELEASE_FLAGS),
        "admission_sha256": admission_sha256,
        "worker_reapi_digest": profile["worker.digest"].decode("ascii").removesuffix("\n"),
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--scratch-root", type=Path, required=True)
    parser.add_argument("--staged-inputs", type=Path, required=True, help="existing Rust fixture assembly")
    parser.add_argument("--admission", type=Path, required=True)
    parser.add_argument("--admission-sha256", required=True)
    parser.add_argument("--worker-pin", type=Path, required=True, help="reviewed hash/size file")
    args = parser.parse_args()
    try:
        report = stage_profile(
            args.scratch_root, args.staged_inputs, args.admission, args.admission_sha256, args.worker_pin,
        )
    except (OSError, ValueError) as error:
        parser.exit(1, f"Stage 0 profile refused: {error}\n")
    print(json.dumps(report, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
