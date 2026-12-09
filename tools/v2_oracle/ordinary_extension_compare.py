"""Check the installed ordinary extension fixture with pinned Bazel."""

import os
from pathlib import Path
import sys

from tools.v2_oracle_lib.bounded_process import capture


def check(bazel: Path, workspace: Path, distdir: Path, output: Path, mode: str = "query") -> None:
    install = Path(os.environ["SLUG_V2_BAZEL_INSTALL_BASE"])
    registry = Path(os.environ["SLUG_V2_BAZEL_REGISTRY"])
    cache = Path(os.environ["SLUG_V2_BAZEL_REPOSITORY_CACHE"])
    version = capture([str(bazel), "--version"], cwd=workspace, timeout=10, max_bytes=4096)
    version.check_returncode()
    if version.stdout.strip() != b"bazel 9.2.0":
        raise ValueError(f"ordinary extension comparison requires Bazel 9.2.0: {version.stdout!r}")
    if mode == "cquery":
        output_flags = ["--output=starlark", "--starlark:expr=str(target.label)", "--noimplicit_deps"]
    elif mode == "query":
        output_flags = ["--output=label", "--consistent_labels"]
    else:
        raise ValueError(f"unknown query mode: {mode!r}")
    result = capture(
        [
            str(bazel), "--ignore_all_rc_files", "--batch",
            f"--install_base={install}", f"--output_base={output}",
            mode, "deps(//use:value)", *output_flags,
            "--lockfile_mode=off", "--repository_disable_download", "--repo_contents_cache=",
            f"--registry={registry.as_uri()}", f"--repository_cache={cache}",
            f"--distdir={distdir}", "--show_progress=false", "--color=no", "--curses=no",
        ],
        cwd=workspace, timeout=40, max_bytes=32 << 10, disk_growth=(output, 1 << 30),
    )
    if result.returncode:
        raise RuntimeError(result.stderr.decode(errors="replace")[-3000:])
    external = output / "external"
    expected_labels = {b"//use:value"}
    for name, expected in (("proof", b"replacement:certified"), ("other", b"replacement")):
        files = list(external.glob(f"*+{name}/value"))
        if len(files) != 1 or files[0].read_bytes() != expected:
            raise ValueError(f"Bazel generated different {name} value bytes")
        if name == "other":
            expected_labels.add(f"@@{files[0].parent.name}//:value".encode())
        message = f"ordinary {name} completed".encode()
        if result.stderr.count(message) != 1:
            raise ValueError(f"Bazel did not print exactly once for {name}: {result.stderr[-3000:]!r}")
    actual_labels = {
        line.removeprefix(b"@@") if line.startswith(b"@@//") else line
        for line in result.stdout.splitlines()
    }
    if actual_labels != expected_labels:
        raise ValueError(f"Bazel query labels differ: {sorted(actual_labels)!r} != {sorted(expected_labels)!r}")
    print("Bazel 9.2.0 matched both generated repositories, query labels and prints.", flush=True)


if __name__ == "__main__":
    bazel, workspace, distdir, output, mode = sys.argv[1:]
    check(Path(bazel), Path(workspace), Path(distdir), Path(output), mode)
