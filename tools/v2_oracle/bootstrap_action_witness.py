"""Read verified REAPI Action components before retiring each bootstrap store."""
from __future__ import annotations

from collections import Counter
import hashlib
import os
from pathlib import Path
import stat
import tempfile

from tools.v2_oracle_lib.bounded_process import capture


MAX_ACTIONS = 4096
COMPONENT_BYTES = 40
ROW_BYTES = 2 * COMPONENT_BYTES
SELECTOR = "action_chain::bootstrap_action_witness::nativelink_bootstrap_action_components"


def capture_components(harness, scratch, workspace, env, endpoint, actions):
    if not 0 < len(actions) <= MAX_ACTIONS:
        raise ValueError("Action CAS witness exceeds the action count bound")
    expected = len(actions) * ROW_BYTES
    with tempfile.NamedTemporaryFile(prefix="aw-", dir=scratch) as request:
        request.write("".join(f"{digest}\n" for digest in actions).encode("ascii"))
        request.flush()
        output = Path(request.name).with_suffix(".bin")
        try:
            result = capture(
                [str(harness), "--exact", SELECTOR, "--ignored"],
                cwd=workspace, timeout=120, max_bytes=16 << 10,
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


def _describe_row(row):
    command, input_root = row
    return {
        "command_digest": _component_digest(command),
        "input_root_digest": _component_digest(input_root),
    }


def summarize_components(data, selected):
    return {
        "rows": len(data) // ROW_BYTES,
        "sha256": hashlib.sha256(data).hexdigest(),
        "selected": _describe_row(_row(memoryview(data), selected)),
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
