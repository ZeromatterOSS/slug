"""Read verified REAPI Action components before retiring each bootstrap store."""
from __future__ import annotations

from collections import Counter
from dataclasses import dataclass
import hashlib
import json
import os
import re
from pathlib import Path
import stat
import tempfile

from tools.v2_oracle_lib.bounded_process import DiskGrowthExceeded, DiskGrowthGuard, capture


MAX_ACTIONS = 4096
COMPONENT_BYTES = 40
ROW_BYTES = 2 * COMPONENT_BYTES
SELECTOR = "action_chain::bootstrap_action_witness::nativelink_bootstrap_action_components"
DIRECTORY_SELECTOR = "action_chain::bootstrap_action_witness::directories::nativelink_bootstrap_directory_witness"
DIRECTORY_COMPARISON_SELECTOR = (
    "action_chain::bootstrap_action_witness::directories::comparison::"
    "nativelink_bootstrap_compare_directories"
)
ARCHIVE_LIMIT = (16 << 20) + (1 + 8192 + MAX_ACTIONS + 65536) * 41 + 13
PARAMETER_SELECTOR = (
    "action_chain::bootstrap_action_witness::parameter::nativelink_bootstrap_rustc_parameter_witness"
)
CAS_DIGEST = re.compile(r"[0-9a-f]{64}/(?:0|[1-9][0-9]{0,18})")


@dataclass(frozen=True)
class PinnedActionHarness:
    path: Path
    fd: int
    identity: tuple[int, ...]

    @staticmethod
    def stamp(info):
        return (info.st_dev, info.st_ino, info.st_size, info.st_mode,
                info.st_mtime_ns, info.st_ctime_ns)

    def check(self):
        if self.stamp(os.fstat(self.fd)) != self.identity:
            raise RuntimeError("pinned Action witness changed")


def _capture_harness(harness, arguments, **options):
    if isinstance(harness, PinnedActionHarness):
        harness.check()
        result = capture([str(harness.path), *arguments], executable_fd=harness.fd, **options)
        harness.check()
        return result
    return capture([str(harness), *arguments], **options)


def capture_components(harness, scratch, workspace, env, endpoint, actions, *, disk_growth=None):
    if not 0 < len(actions) <= MAX_ACTIONS:
        raise ValueError("Action CAS witness exceeds the action count bound")
    expected = len(actions) * ROW_BYTES
    with tempfile.NamedTemporaryFile(prefix="aw-", dir=scratch) as request:
        request.write("".join(f"{digest}\n" for digest in actions).encode("ascii"))
        request.flush()
        output = Path(request.name).with_suffix(".bin")
        try:
            result = _capture_harness(
                harness, ["--exact", SELECTOR, "--ignored"],
                cwd=workspace, timeout=120, max_bytes=16 << 10, disk_growth=disk_growth,
                env={
                    **env, "SLUG_V2_NATIVELINK_ENDPOINT": endpoint,
                    "SLUG_V2_BOOTSTRAP_ACTIONS": request.name,
                    "SLUG_V2_BOOTSTRAP_ACTION_COMPONENTS": str(output),
                },
            )
            if result.returncode:
                raise RuntimeError(f"Action CAS witness exited {result.returncode}: "
                                   f"{result.stdout[-900:]!r} {result.stderr[-500:]!r}")
            if b"1 passed; 0 failed; 0 ignored" not in result.stdout:
                raise RuntimeError("Action CAS witness did not run its exact test")
            fd = os.open(output, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
            with os.fdopen(fd, "rb") as stream:
                info = os.fstat(stream.fileno())
                if not stat.S_ISREG(info.st_mode) or info.st_size != expected:
                    raise RuntimeError("Action CAS witness returned an invalid component file")
                data = stream.read(expected + 1)
            if len(data) != expected:
                raise RuntimeError("Action CAS witness returned a different row count")
            return data
        finally:
            output.unlink(missing_ok=True)


def _row(view, ordinal):
    start = ordinal * ROW_BYTES
    split = start + COMPONENT_BYTES
    return view[start:split], view[split:split + COMPONENT_BYTES]


def _component_digest(component):
    return f"{component[:32].hex()}/{int.from_bytes(component[32:], 'little')}"


@dataclass(frozen=True)
class ActionDirectoryArchive:
    path: Path
    actions: tuple[str, ...]
    producers: tuple[str, ...] | None
    components: bytes
    selected: int
    archive_sha256: str = ""

    def roots(self):
        indices = (self.selected, *range(len(self.actions)))
        if (not 0 <= self.selected < len(self.actions) <= MAX_ACTIONS
                or len(self.components) != len(self.actions) * ROW_BYTES):
            raise ValueError("Directory witness requires a complete Action component table")
        return tuple(dict.fromkeys(
            _component_digest(_row(memoryview(self.components), index)[1])
            for index in indices
        ))

    def root(self, ordinal):
        if not 0 <= ordinal < len(self.actions):
            raise ValueError("Directory witness producer ordinal outside its Action table")
        return _component_digest(_row(memoryview(self.components), ordinal)[1])


def _selector_result(result, prefix, witness):
    if result.returncode or b"1 passed; 0 failed; 0 ignored" not in result.stdout:
        raise RuntimeError(f"{witness} selector failed, stderr tail {result.stderr[-512:]!r}")
    rows = [line[len(prefix):] for line in result.stdout.splitlines() if line.startswith(prefix)]
    if len(rows) != 1:
        raise RuntimeError(f"{witness} selector did not emit one receipt")
    value = json.loads(rows[0])
    if not isinstance(value, dict):
        raise RuntimeError(f"invalid {witness} receipt")
    return value


def capture_rustc_parameter(harness, workspace, env, endpoint, action, primary, *, disk_growth=None):
    result = _capture_harness(
        harness, ["--exact", PARAMETER_SELECTOR, "--ignored", "--nocapture"],
        cwd=workspace, env={
            **env, "SLUG_V2_NATIVELINK_ENDPOINT": endpoint,
            "SLUG_V2_BOOTSTRAP_RUSTC_ACTION": action,
            "SLUG_V2_BOOTSTRAP_RUSTC_PRIMARY": primary,
        },
        timeout=25, max_bytes=8 << 10, disk_growth=disk_growth,
    )
    row = _selector_result(result, b"slug_rustc_parameter=", "Rustc parameter witness")
    if (row.get("action") != action or row.get("primary") != primary
            or row.get("path") != f"{primary}-0.params" or row.get("is_executable") is not True
            or any(not isinstance(row.get(key), str) or not CAS_DIGEST.fullmatch(row[key])
                   for key in ("command", "input_root", "digest"))
            or not 0 < int(row["digest"].split("/")[1]) <= 4 << 20
            or type(row.get("argument")) is not int or row["argument"] < 0
            or "argv_sha256" in row and (not isinstance(row["argv_sha256"], str)
                                        or not re.fullmatch(r"[0-9a-f]{64}", row["argv_sha256"]))
            or type(row.get("lines")) is not int or not 0 < row["lines"] <= 65_536):
        raise RuntimeError("Rustc parameter witness could not bind the selected Action")
    return row


def _archive_sha256(path):
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as stream:
        info = os.fstat(stream.fileno())
        if not stat.S_ISREG(info.st_mode) or not 0 < info.st_size <= ARCHIVE_LIMIT:
            raise RuntimeError("invalid Directory witness archive")
        digest = hashlib.sha256()
        remaining = info.st_size
        while remaining:
            block = stream.read(min(remaining, 64 << 10))
            if not block:
                raise RuntimeError("Directory witness archive shrank")
            digest.update(block)
            remaining -= len(block)
        if stream.read(1):
            raise RuntimeError("Directory witness archive grew")
    return digest.hexdigest()


def capture_directory_witness(harness, scratch, workspace, env, endpoint, archive, disk_growth):
    """Read only input Directory messages using the already verified Action index."""
    if isinstance(disk_growth, int):
        disk_growth = DiskGrowthGuard(scratch, disk_growth)
    roots = archive.roots()
    if os.path.lexists(archive.path):
        raise RuntimeError("Directory witness archive already exists")
    try:
        with tempfile.NamedTemporaryFile(prefix="directory-roots-", dir=scratch) as request:
            request.write("".join(f"{root}\n" for root in roots).encode("ascii"))
            request.flush()
            result = _capture_harness(
                harness, ["--exact", DIRECTORY_SELECTOR, "--ignored", "--nocapture"],
                cwd=workspace, timeout=120, max_bytes=16 << 10, disk_growth=disk_growth,
                env={
                    **env, "SLUG_V2_NATIVELINK_ENDPOINT": endpoint,
                    "SLUG_V2_BOOTSTRAP_DIRECTORY_ROOTS": request.name,
                    "SLUG_V2_BOOTSTRAP_DIRECTORY_WITNESS": str(archive.path),
                },
            )
        summary = _selector_result(result, b"slug_directory_witness=", "Directory witness")
        if summary.get("selected_root") != roots[0] or summary.get("roots") != len(roots):
            raise RuntimeError("Directory witness receipt root mismatch")
        return {**summary, "sha256": _archive_sha256(archive.path)}
    except BaseException:
        archive.path.unlink(missing_ok=True)
        raise


def compare_directory_archives(harness, workspace, env, first, second, comparison, *,
                               disk_growth=None):
    """Compare exact producer pairs without reopening either NativeLink store."""
    pairs = {"selected_rustc": (first.selected, second.selected, None)}
    changed = (comparison or {}).get("first_difference")
    if changed is not None and "producer_sha256" in changed:
        producer = changed["producer_sha256"]
        left, right = changed["first"]["ordinal"], changed["second"]["ordinal"]
        for archive, index, side in ((first, left, "first"), (second, right, "second")):
            root = archive.root(index)
            if (archive.producers is None or archive.producers[index] != producer
                    or archive.actions[index] != changed[side]["action_digest"]
                    or root != changed[side]["input_root_digest"]):
                raise RuntimeError("Directory witness producer mismatch")
        pairs["first_changed_producer"] = left, right, producer

    report = {}
    for name, (left, right, producer) in pairs.items():
        roots = {"first_root": first.root(left), "second_root": second.root(right)}
        row = {**roots, "first_ordinal": left, "second_ordinal": right}
        if producer is not None:
            row["producer_sha256"] = producer
        if roots["first_root"] == roots["second_root"]:
            row.update(rows=[], visits=0, decoded_bytes=0, truncated=False)
        else:
            try:
                if not first.archive_sha256 or not second.archive_sha256:
                    raise RuntimeError("missing captured Directory archive digest")
                result = _capture_harness(
                    harness, ["--exact", DIRECTORY_COMPARISON_SELECTOR, "--ignored", "--nocapture"],
                    cwd=workspace, env={
                        **env, "SLUG_V2_BOOTSTRAP_DIRECTORY_FIRST": str(first.path),
                        "SLUG_V2_BOOTSTRAP_DIRECTORY_SECOND": str(second.path),
                        "SLUG_V2_BOOTSTRAP_DIRECTORY_FIRST_SHA256": first.archive_sha256,
                        "SLUG_V2_BOOTSTRAP_DIRECTORY_SECOND_SHA256": second.archive_sha256,
                        "SLUG_V2_BOOTSTRAP_DIRECTORY_FIRST_ROOT": roots["first_root"],
                        "SLUG_V2_BOOTSTRAP_DIRECTORY_SECOND_ROOT": roots["second_root"],
                    },
                    timeout=25, max_bytes=20 << 10, disk_growth=disk_growth,
                )
                result = _selector_result(result, b"slug_directory_comparison=", "Directory comparison")
                if any(result.get(key) != value for key, value in roots.items()):
                    raise RuntimeError("Directory comparison receipt root mismatch")
            except DiskGrowthExceeded:
                raise
            except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
                row["error"] = str(error)[-512:]
            else:
                row.update(result)
        report[name] = row
    return report


def _describe_row(row):
    command, input_root = row
    return {
        "command_digest": _component_digest(command),
        "input_root_digest": _component_digest(input_root),
    }


def summarize_components(data, actions, selected):
    if len(data) != len(actions) * ROW_BYTES or not 0 <= selected < len(actions):
        raise ValueError("Action CAS rows or selected ordinal differ from the request")
    return {
        "rows": len(actions),
        "sha256": hashlib.sha256(data).hexdigest(),
        "selected": {
            "action_ordinal": selected,
            "action_digest": actions[selected],
            **_describe_row(_row(memoryview(data), selected)),
        },
    }


def compare_components(first_actions, second_actions, first_data, second_data, *,
                       first_producers=None, second_producers=None):
    first, second = memoryview(first_data), memoryview(second_data)
    counts = Counter()
    first_difference = None
    conflicts = 0
    paired = moved = 0
    by_producer = first_producers is not None and second_producers is not None
    if by_producer:
        second_ordinals = {producer: ordinal for ordinal, producer in enumerate(second_producers)}
        positions = ((index, second_ordinals[producer]) for index, producer in enumerate(first_producers)
                     if producer in second_ordinals)
    else:
        positions = ((index, index) for index in range(min(len(first_actions), len(second_actions))))
    for first_ordinal, second_ordinal in positions:
        paired += 1
        moved += first_ordinal != second_ordinal
        left, right = first_actions[first_ordinal], second_actions[second_ordinal]
        left_row, right_row = _row(first, first_ordinal), _row(second, second_ordinal)
        if left == right:
            conflicts += left_row != right_row
            continue
        command_changed = left_row[0] != right_row[0]
        root_changed = left_row[1] != right_row[1]
        counts[command_changed, root_changed] += 1
        if first_difference is None:
            first_difference = {
                "first": {"ordinal": first_ordinal, "action_digest": left, **_describe_row(left_row)},
                "second": {"ordinal": second_ordinal, "action_digest": right, **_describe_row(right_row)},
            }
            if by_producer:
                first_difference["producer_sha256"] = first_producers[first_ordinal]
    return {
        "paired_by": "producer_sha256" if by_producer else "plan_ordinal",
        "moved_producers": moved,
        "command_only_slots": counts[True, False],
        "input_root_only_slots": counts[False, True],
        "both_component_slots": counts[True, True],
        "other_action_fields_slots": counts[False, False],
        "unpaired_slots": len(first_actions) + len(second_actions) - 2 * paired,
        "equal_action_component_conflicts": conflicts,
        "first_difference": first_difference,
    }
