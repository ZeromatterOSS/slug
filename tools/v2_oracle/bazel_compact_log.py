"""Read the selected Rustc evidence from the pinned Bazel 9.2 compact log.

Wire source: 8220c6198837d5c13d53fea211cf3282aa12408a,
src/main/protobuf/spawn.proto (ExecLogEntry). The guarded caller supplies a
decompressed binary stream and verifies decompressor completion separately.
"""

from array import array
from contextlib import contextmanager
from dataclasses import dataclass
from enum import StrEnum, auto
import hashlib
import os
import re
import stat
from uuid import UUID

MAX_COMPRESSED_BYTES = 64 << 20
MAX_LOG_BYTES = 128 << 20
MAX_FRAME_BYTES = 8 << 20
MAX_ENTRIES = 262_144
MAX_FIELDS = 4 * MAX_ENTRIES
MAX_TRACKED = 32_768
MAX_ARGV = 4096
MAX_WORD = 65_536
MAX_PARAM_BYTES = 4 << 20
MAX_OUTPUT_BYTES = 512 << 20
MAX_PATH = 4096
SHA256 = re.compile(r"[0-9a-f]{64}")
OWNER = "@@//app/slug_reapi_cache_v2:slug_reapi_cache_v2"
CLI_OWNER = "@@//app/slug_cli_v2:slug"
LOADING_TEST_OWNER = "@@//app/slug_loading_v2:slug_loading_v2_test"
DIRECTORY_FLAGS = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC


@dataclass(frozen=True)
class SelectedRustc:
    """One unique regular-output action already paired in both Aquery captures."""
    configuration: str
    action_key: str
    primary: str
    outputs: tuple[str, ...]
    arguments: tuple[str, ...]
    owner: str = OWNER


@dataclass(frozen=True)
class Digest:
    sha256: str
    size: int


class Reason(StrEnum):
    AMBIGUOUS_SELECTED_RUSTC_OUTPUTS = auto()
    COMPRESSED_BYTE_LIMIT = auto()
    DECODED_BYTE_LIMIT = auto()
    DIGEST_FUNCTION_DIFFERS = auto()
    ENTRY_COUNT_LIMIT = auto()
    FRAME_BYTE_LIMIT = auto()
    INVOCATION_ID_DIFFERS = auto()
    PROTOBUF_FIELD_LIMIT = auto()
    PROTOBUF_INTEGER_OUT_OF_RANGE = auto()
    PROTOBUF_TEXT_ENCODING = auto()
    PROTOBUF_TEXT_OUT_OF_RANGE = auto()
    SELECTED_MEMBERSHIP_STORAGE_LIMIT = auto()
    SELECTED_OUTPUT_BYTE_LIMIT = auto()
    WITNESS_CHANGED_DURING_READ = auto()
    WITNESS_CROSSED_THE_PRIVATE_BASE_DEVICE = auto()
    WITNESS_IS_NOT_A_REGULAR_FILE_ON_THE_PRIVATE_BASE = auto()
    WITNESS_PATH_CHANGED_DURING_READ = auto()
    DUPLICATE_PROTOBUF_FIELD = auto()
    DUPLICATE_SELECTED_SPAWN_FIELD = auto()
    EXPECTED_PROTOBUF_SUBMESSAGE = auto()
    INVALID_FILE_DIGEST = auto()
    INVALID_ENTRY_KIND = auto()
    INVALID_ENTRY_PAYLOAD = auto()
    INVALID_PACKED_IDS = auto()
    INVALID_PROTOBUF_TAG = auto()
    INVALID_REFERENCE_ORDER_OR_KIND = auto()
    INVALID_SPAWN_OUTPUT = auto()
    INVALID_EXPECTED_INVOCATION_ID = auto()
    INVALID_SELECTED_RUSTC_ACTION = auto()
    INVALID_SELECTED_RUSTC_ACTIONS = auto()
    INVALID_SELECTED_EXECROOT_PATH = auto()
    MATERIALIZED_ACTION_ROSTER_DIFFERS = auto()
    MATERIALIZED_OUTPUT_DIGEST_DIFFERS = auto()
    MATERIALIZED_OUTPUT_ENDED_EARLY = auto()
    MATERIALIZED_OUTPUT_ORDER_DIFFERS = auto()
    MATERIALIZED_OUTPUT_SIZE_DIFFERS = auto()
    MATERIALIZED_PARAMETER_DIGEST_DIFFERS = auto()
    MATERIALIZED_PARAMETER_DOES_NOT_RECONSTRUCT_PAIRED_ARGV = auto()
    MATERIALIZED_PARAMETER_FRAMING_DIFFERS = auto()
    MATERIALIZED_PARAMETER_REFERENCE_DIFFERS = auto()
    MATERIALIZED_PARAMETER_SIZE_DIFFERS = auto()
    MISSING_FILE_DIGEST = auto()
    MISSING_INITIAL_INVOCATION = auto()
    MISSING_OR_DUPLICATE_REFERENCE_ID = auto()
    MISSING_SELECTED_EXECUTION = auto()
    NONCANONICAL_INVOCATION_ID = auto()
    OVERSIZED_PROTOBUF_VARINT = auto()
    REPEATED_INVOCATION = auto()
    SELECTED_RUSTC_LOGICAL_ARGV_BYTE_LIMIT = auto()
    SELECTED_RUSTC_LOGICAL_ARGV_OUTSIDE_ASCII_SCOPE = auto()
    SELECTED_RUSTC_PARAMETER_IS_ALSO_A_DECLARED_OUTPUT = auto()
    SELECTED_ARGV_COUNT_LIMIT = auto()
    SELECTED_OUTPUT_COUNT_LIMIT = auto()
    SELECTED_SPAWN_CACHE_HIT = auto()
    SELECTED_SPAWN_EXIT_OR_STATUS_DIFFERS = auto()
    SELECTED_SPAWN_MNEMONIC_DIFFERS = auto()
    SELECTED_SPAWN_OUTPUT_ORDER_OR_SET_DIFFERS = auto()
    SELECTED_SPAWN_OWNER_DIFFERS = auto()
    SELECTED_SPAWN_PARAMETER_INPUT_ABSENT = auto()
    SELECTED_SPAWN_PARAMETER_INPUT_AMBIGUOUS = auto()
    SELECTED_SPAWN_PARAMETER_INPUT_DIGEST_OR_SIZE_DIFFERS = auto()
    SELECTED_SPAWN_PARAMETER_REFERENCE_DIFFERS = auto()
    SELECTED_SPAWN_PRODUCER_REPEATED = auto()
    SELECTED_SPAWN_RUNNER_DIFFERS = auto()
    TRUNCATED_FRAME = auto()
    TRUNCATED_FRAME_HEADER = auto()
    TRUNCATED_PACKED_IDS = auto()
    TRUNCATED_PROTOBUF_FIELD = auto()
    TRUNCATED_PROTOBUF_VARINT = auto()
    UNADMITTED_PROTOBUF_WIRE_TYPE = auto()
    UNEXPECTED_EVENT_ID = auto()
    UNPROVED_SELECTED_REGULAR_OUTPUTS = auto()
    UNTERMINATED_PROTOBUF_VARINT = auto()


class CompactRefusal(ValueError):
    def __init__(self, reason):
        if type(reason) is not Reason:
            raise TypeError("expected a compact refusal reason")
        self.reason = reason.value
        super().__init__(self.reason)


def reject(reason):
    raise CompactRefusal(reason)


def uint(value, limit):
    if type(value) is not int or not 0 <= value <= limit:
        reject(Reason.PROTOBUF_INTEGER_OUT_OF_RANGE)
    return value


def chars(value, limit, encoding="utf-8"):
    if not isinstance(value, memoryview) or len(value) > limit:
        reject(Reason.PROTOBUF_TEXT_OUT_OF_RANGE)
    try:
        return bytes(value).decode(encoding)
    except UnicodeError:
        reject(Reason.PROTOBUF_TEXT_ENCODING)


def relative_path(path):
    if (type(path) is not str or not path.isascii() or not 0 < len(path) <= MAX_PATH
            or any(part in ("", ".", "..") for part in path.split("/"))
            or any(ord(char) < 32 or ord(char) == 127 for char in path)):
        reject(Reason.INVALID_SELECTED_EXECROOT_PATH)
    return path


def varint(read_byte):
    result = 0
    for shift in range(0, 70, 7):
        byte = read_byte()
        if shift == 63 and byte > 1:
            reject(Reason.OVERSIZED_PROTOBUF_VARINT)
        result |= (byte & 127) << shift
        if byte < 128:
            return result
    reject(Reason.UNTERMINATED_PROTOBUF_VARINT)


class Fields:
    def __init__(self):
        self.left = MAX_FIELDS

    def charge(self):
        if not self.left:
            reject(Reason.PROTOBUF_FIELD_LIMIT)
        self.left -= 1

    def __call__(self, data):
        if not isinstance(data, memoryview):
            reject(Reason.EXPECTED_PROTOBUF_SUBMESSAGE)
        at = 0

        def next_byte():
            nonlocal at
            if at == len(data):
                reject(Reason.TRUNCATED_PROTOBUF_VARINT)
            byte = data[at]
            at += 1
            return byte

        while at < len(data):
            self.charge()
            tag = varint(next_byte)
            number, wire = tag >> 3, tag & 7
            if not 0 < number < 1 << 29:
                reject(Reason.INVALID_PROTOBUF_TAG)
            if wire == 0:
                yield number, varint(next_byte)
            elif wire in (1, 2, 5):
                size = {1: 8, 5: 4}[wire] if wire != 2 else varint(next_byte)
                end = at + size
                if end > len(data):
                    reject(Reason.TRUNCATED_PROTOBUF_FIELD)
                yield number, data[at:end] if wire == 2 else None
                at = end
            else:
                reject(Reason.UNADMITTED_PROTOBUF_WIRE_TYPE)

    def ids(self, value):
        if type(value) is int:
            yield uint(value, MAX_ENTRIES)
            return
        if not isinstance(value, memoryview):
            reject(Reason.INVALID_PACKED_IDS)
        at = 0

        def next_byte():
            nonlocal at
            if at == len(value):
                reject(Reason.TRUNCATED_PACKED_IDS)
            byte = value[at]
            at += 1
            return byte

        while at < len(value):
            self.charge()
            yield uint(varint(next_byte), MAX_ENTRIES)


def singular(fields, data, numbers):
    values = {}
    for number, value in fields(data):
        if number in numbers:
            if number in values:
                reject(Reason.DUPLICATE_PROTOBUF_FIELD)
            values[number] = value
    return values


def framed(stream):
    total = 0
    for _ in range(MAX_ENTRIES):
        first = stream.read(1)
        if not first:
            return
        left = first[0]

        def next_byte():
            nonlocal left, total
            total += 1
            if total > MAX_LOG_BYTES:
                reject(Reason.DECODED_BYTE_LIMIT)
            if left is not None:
                byte, left = left, None
                return byte
            byte = stream.read(1)
            if not byte:
                reject(Reason.TRUNCATED_FRAME_HEADER)
            return byte[0]

        length = varint(next_byte)
        if not 0 < length <= MAX_FRAME_BYTES or length > MAX_LOG_BYTES - total:
            reject(Reason.FRAME_BYTE_LIMIT)
        total += length
        data = stream.read(length)
        if len(data) != length:
            reject(Reason.TRUNCATED_FRAME)
        yield memoryview(data)
    if stream.read(1):
        reject(Reason.ENTRY_COUNT_LIMIT)


def read_digest(fields, data):
    if not isinstance(data, memoryview):
        reject(Reason.MISSING_FILE_DIGEST)
    row = singular(fields, data, (1, 2, 3))
    digest = chars(row.get(1), 64, "ascii")
    size = uint(row.get(2, 0), MAX_OUTPUT_BYTES)
    if SHA256.fullmatch(digest) is None or 3 in row:
        reject(Reason.INVALID_FILE_DIGEST)
    return Digest(digest, size)


def validate_selection(selected):
    if type(selected) is not tuple or not 0 < len(selected) <= 8:
        reject(Reason.INVALID_SELECTED_RUSTC_ACTIONS)
    paths, params, by_paths = set(), set(), {}
    argument_bytes = 0
    for row in selected:
        if (type(row) is not SelectedRustc
                or type(row.owner) is not str or row.owner not in (OWNER, CLI_OWNER, LOADING_TEST_OWNER)
                or type(row.configuration) is not str or SHA256.fullmatch(row.configuration) is None
                or type(row.action_key) is not str or SHA256.fullmatch(row.action_key) is None
                or type(row.outputs) is not tuple or not 0 < len(row.outputs) <= 64
                or row.outputs.count(row.primary) != 1 or len(set(row.outputs)) != len(row.outputs)
                or type(row.arguments) is not tuple or not 0 < len(row.arguments) <= MAX_ARGV):
            reject(Reason.INVALID_SELECTED_RUSTC_ACTION)
        if any(type(word) is not str or not word.isascii() or len(word) > MAX_WORD
               or "\0" in word or "\r" in word or "\n" in word for word in row.arguments):
            reject(Reason.SELECTED_RUSTC_LOGICAL_ARGV_OUTSIDE_ASCII_SCOPE)
        argument_bytes += sum(len(word) for word in row.arguments)
        if argument_bytes > 4 << 20:
            reject(Reason.SELECTED_RUSTC_LOGICAL_ARGV_BYTE_LIMIT)
        for path in row.outputs:
            relative_path(path)
        param = relative_path(row.primary + "-0.params")
        if paths.intersection(row.outputs) or param in params:
            reject(Reason.AMBIGUOUS_SELECTED_RUSTC_OUTPUTS)
        paths.update(row.outputs)
        params.add(param)
        by_paths[row.outputs] = row
    if paths & params:
        reject(Reason.SELECTED_RUSTC_PARAMETER_IS_ALSO_A_DECLARED_OUTPUT)
    return paths, params, by_paths


def merge_member(members, path, entry):
    seen = members.get(path)
    members[path] = entry if seen is None or seen == entry else -1


def read_compact(stream, invocation_id, selected):
    """Return log facts for the selected actions after reaching framed EOF.

    The stream must block for full reads and the guarded caller must also
    verify success and complete EOF of its zstd decoder. Paths, digests and
    argv never leave the authenticated fixture's caller unless it publishes
    its own bounded receipt.
    """
    try:
        invocation = str(UUID(invocation_id))
    except (AttributeError, TypeError, ValueError):
        reject(Reason.INVALID_EXPECTED_INVOCATION_ID)
    if invocation != invocation_id:
        reject(Reason.NONCANONICAL_INVOCATION_ID)
    output_paths, params, by_paths = validate_selection(selected)
    watched = output_paths | params
    ancestors = {}
    for param in params:
        parts = param.split("/")
        for i in range(1, len(parts)):
            ancestors.setdefault("/".join(parts[:i]), set()).add(param)

    fields = Fields()
    kinds = array("B", [0]) * (MAX_ENTRIES + 1)
    path_entries, digests, input_sets, matches = {}, {}, {}, {}
    tracked = 0
    invocation_seen = False

    def earlier(value, allowed):
        entry = uint(value, MAX_ENTRIES)
        if not entry or kinds[entry] not in allowed:
            reject(Reason.INVALID_REFERENCE_ORDER_OR_KIND)
        return entry

    def log_output(data):
        row = singular(fields, data, (4, 5))
        if row.keys() == {4}:
            return chars(row[4], MAX_PATH), None
        if row.keys() != {5}:
            reject(Reason.INVALID_SPAWN_OUTPUT)
        entry = earlier(row[5], (3, 4, 5))
        return path_entries.get(entry), entry

    for data in framed(stream):
        entry = singular(fields, data, range(1, 11))
        kind = tuple(number for number in entry if number != 1)
        if len(kind) != 1:
            reject(Reason.INVALID_ENTRY_KIND)
        kind = kind[0]
        identity = uint(entry.get(1, 0), MAX_ENTRIES)
        payload = entry[kind]
        if not isinstance(payload, memoryview):
            reject(Reason.INVALID_ENTRY_PAYLOAD)
        if not invocation_seen:
            if kind != 2 or identity:
                reject(Reason.MISSING_INITIAL_INVOCATION)
            info = singular(fields, payload, (1, 4))
            if not isinstance(info.get(1), memoryview) or info[1] != b"SHA-256":
                reject(Reason.DIGEST_FUNCTION_DIFFERS)
            if not isinstance(info.get(4), memoryview) or info[4] != invocation.encode("ascii"):
                reject(Reason.INVOCATION_ID_DIFFERS)
            invocation_seen = True
            continue
        if kind == 2:
            reject(Reason.REPEATED_INVOCATION)
        if kind in (7, 8):
            if identity:
                reject(Reason.UNEXPECTED_EVENT_ID)
        elif not identity or kinds[identity]:
            reject(Reason.MISSING_OR_DUPLICATE_REFERENCE_ID)

        if kind in (3, 4, 5, 10):
            numbers = (1, 2) if kind == 3 else (1,)
            row = singular(fields, payload, numbers)
            path = chars(row.get(1), MAX_PATH)
            if path in watched or (kind != 3 and path in ancestors):
                path_entries[identity] = path
                if kind == 3:
                    digests[identity] = read_digest(fields, row.get(2))
                tracked += 1
        elif kind == 6:
            members = {}
            for number, values in fields(payload):
                if number == 4:
                    for child in fields.ids(values):
                        child = earlier(child, (6,))
                        for path, entry_id in input_sets.get(child, {}).items():
                            fields.charge()
                            merge_member(members, path, entry_id)
                elif number == 5:
                    for child in fields.ids(values):
                        child = earlier(child, (3, 4, 5, 10))
                        path = path_entries.get(child)
                        if path in params:
                            merge_member(members, path, child if kinds[child] == 3 else -1)
                        if kinds[child] != 3:
                            for param in ancestors.get(path, ()):
                                fields.charge()
                                merge_member(members, param, -1)
            if members:
                input_sets[identity] = members
                tracked += 1 + len(members)
        elif kind == 7:
            relevant = False
            for number, value in fields(payload):
                if number == 6 and log_output(value)[0] in output_paths:
                    relevant = True
            if relevant:
                outputs, arguments, scalar = [], [], {}
                for number, value in fields(payload):
                    if number == 1:
                        if len(arguments) == MAX_ARGV:
                            reject(Reason.SELECTED_ARGV_COUNT_LIMIT)
                        arguments.append(chars(value, MAX_WORD, "ascii"))
                    elif number == 6:
                        if len(outputs) == 64:
                            reject(Reason.SELECTED_OUTPUT_COUNT_LIMIT)
                        outputs.append(log_output(value))
                    elif number in (4, 7, 8, 9, 10, 11, 12):
                        if number in scalar:
                            reject(Reason.DUPLICATE_SELECTED_SPAWN_FIELD)
                        scalar[number] = value
                paths = tuple(path for path, _ in outputs)
                row = by_paths.get(paths)
                if row is None:
                    reject(Reason.SELECTED_SPAWN_OUTPUT_ORDER_OR_SET_DIFFERS)
                if row.primary in matches:
                    reject(Reason.SELECTED_SPAWN_PRODUCER_REPEATED)
                owner = scalar.get(7)
                owner_wire = (row.owner.encode("ascii"), row.owner.removeprefix("@@").encode("ascii"))
                if not isinstance(owner, memoryview) or owner not in owner_wire:
                    reject(Reason.SELECTED_SPAWN_OWNER_DIFFERS)
                if not isinstance(scalar.get(8), memoryview) or scalar[8] != b"Rustc":
                    reject(Reason.SELECTED_SPAWN_MNEMONIC_DIFFERS)
                if not isinstance(scalar.get(11), memoryview) or scalar[11] != b"local":
                    reject(Reason.SELECTED_SPAWN_RUNNER_DIFFERS)
                if uint(scalar.get(12, 0), 1):
                    reject(Reason.SELECTED_SPAWN_CACHE_HIT)
                if uint(scalar.get(9, 0), 255) or chars(scalar.get(10, memoryview(b"")), 32):
                    reject(Reason.SELECTED_SPAWN_EXIT_OR_STATUS_DIFFERS)
                if any(entry_id not in digests for _, entry_id in outputs):
                    reject(Reason.UNPROVED_SELECTED_REGULAR_OUTPUTS)
                param = row.primary + "-0.params"
                marker = "@" + param
                if arguments.count(marker) != 1 or arguments[0] == marker:
                    reject(Reason.SELECTED_SPAWN_PARAMETER_REFERENCE_DIFFERS)
                input_id = earlier(scalar.get(4, 0), (6,))
                param_id = input_sets.get(input_id, {}).get(param)
                digest = digests.get(param_id)
                if param_id is None:
                    reject(Reason.SELECTED_SPAWN_PARAMETER_INPUT_ABSENT)
                if param_id == -1:
                    reject(Reason.SELECTED_SPAWN_PARAMETER_INPUT_AMBIGUOUS)
                if digest is None or not 0 < digest.size <= MAX_PARAM_BYTES:
                    reject(Reason.SELECTED_SPAWN_PARAMETER_INPUT_DIGEST_OR_SIZE_DIFFERS)
                matches[row.primary] = (
                    tuple(arguments), marker[1:], digest,
                    tuple((path, digests[entry_id]) for path, entry_id in outputs),
                )
        if identity:
            kinds[identity] = kind
        if tracked > MAX_TRACKED:
            reject(Reason.SELECTED_MEMBERSHIP_STORAGE_LIMIT)

    if not invocation_seen:
        reject(Reason.MISSING_INITIAL_INVOCATION)
    if set(matches) != {row.primary for row in selected}:
        reject(Reason.MISSING_SELECTED_EXECUTION)
    return matches


def identity(info):
    return (info.st_dev, info.st_ino, info.st_mode, info.st_size, info.st_mtime_ns, info.st_ctime_ns)


@contextmanager
def owned_parent(root_fd, relative):
    parts = relative_path(relative).split("/")
    root = os.fstat(root_fd)
    parent = os.dup(root_fd)
    try:
        for part in parts[:-1]:
            child = os.open(part, DIRECTORY_FLAGS, dir_fd=parent)
            os.close(parent)
            parent = child
            if os.fstat(parent).st_dev != root.st_dev:
                reject(Reason.WITNESS_CROSSED_THE_PRIVATE_BASE_DEVICE)
        yield parent, parts[-1], root.st_dev
    finally:
        os.close(parent)


@contextmanager
def open_owned_file(root_fd, relative):
    flags = os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC
    with owned_parent(root_fd, relative) as (parent, name, device):
        with os.fdopen(os.open(name, flags, dir_fd=parent), "rb") as stream:
            info = os.fstat(stream.fileno())
            if not stat.S_ISREG(info.st_mode) or info.st_dev != device:
                reject(Reason.WITNESS_IS_NOT_A_REGULAR_FILE_ON_THE_PRIVATE_BASE)
            yield stream, info
            current = identity(os.fstat(stream.fileno()))
            # Rewalk from the held base and also check the original parent FD.
            # A same-name ancestor replacement cannot authenticate a different file.
            if current != identity(info) or identity(os.stat(name, dir_fd=parent, follow_symlinks=False)) != current:
                reject(Reason.WITNESS_CHANGED_DURING_READ)
            with owned_parent(root_fd, relative) as (current_parent, current_name, _):
                if (identity(os.fstat(current_parent))[:2] != identity(os.fstat(parent))[:2]
                        or identity(os.stat(current_name, dir_fd=current_parent, follow_symlinks=False)) != current):
                    reject(Reason.WITNESS_PATH_CHANGED_DURING_READ)


def verify_materialized(base_fd, execroot_relative, selected, matches):
    """Authenticate all named files and reconstruct the exact paired argv."""
    execroot_relative = relative_path(execroot_relative)
    if set(matches) != {row.primary for row in selected}:
        reject(Reason.MATERIALIZED_ACTION_ROSTER_DIFFERS)
    total = 0
    for row in selected:
        _, _, _, outputs = matches[row.primary]
        for _, digest in outputs:
            total += digest.size
            if total > MAX_OUTPUT_BYTES:
                reject(Reason.SELECTED_OUTPUT_BYTE_LIMIT)
        if tuple(path for path, _ in outputs) != row.outputs:
            reject(Reason.MATERIALIZED_OUTPUT_ORDER_DIFFERS)

    verified = {}
    for row in selected:
        arguments, param, parameter, outputs = matches[row.primary]
        if param != row.primary + "-0.params" or arguments.count("@" + param) != 1:
            reject(Reason.MATERIALIZED_PARAMETER_REFERENCE_DIFFERS)
        with open_owned_file(base_fd, execroot_relative + "/" + param) as (stream, info):
            if info.st_size != parameter.size or not 0 < info.st_size <= MAX_PARAM_BYTES:
                reject(Reason.MATERIALIZED_PARAMETER_SIZE_DIFFERS)
            payload = stream.read(info.st_size + 1)
            if len(payload) != parameter.size or hashlib.sha256(payload).hexdigest() != parameter.sha256:
                reject(Reason.MATERIALIZED_PARAMETER_DIGEST_DIFFERS)
            if (not payload.isascii() or not payload.endswith(b"\n") or b"\r" in payload
                    or b"\0" in payload or payload.count(b"\n") > MAX_ARGV):
                reject(Reason.MATERIALIZED_PARAMETER_FRAMING_DIFFERS)
        words = tuple(payload[:-1].decode("ascii").split("\n"))
        marker = arguments.index("@" + param)
        if (marker == 0 or any(word.startswith("@") for word in words)
                or arguments[:marker] + words + arguments[marker + 1:] != row.arguments):
            reject(Reason.MATERIALIZED_PARAMETER_DOES_NOT_RECONSTRUCT_PAIRED_ARGV)
        custody = []
        for path, expected in outputs:
            with open_owned_file(base_fd, execroot_relative + "/" + path) as (stream, info):
                if info.st_size != expected.size:
                    reject(Reason.MATERIALIZED_OUTPUT_SIZE_DIFFERS)
                digest = hashlib.sha256()
                left = expected.size
                while left:
                    chunk = stream.read(min(left, 1 << 20))
                    if not chunk:
                        reject(Reason.MATERIALIZED_OUTPUT_ENDED_EARLY)
                    digest.update(chunk)
                    left -= len(chunk)
                if stream.read(1) or digest.hexdigest() != expected.sha256:
                    reject(Reason.MATERIALIZED_OUTPUT_DIGEST_DIFFERS)
                custody.append((path, expected, stat.S_IMODE(info.st_mode)))
        verified[row.primary] = {
            "configuration": row.configuration,
            "action_key": row.action_key,
            "parameter_argument": marker,
            "parameter_digest": parameter,
            "parameter_bytes": payload,
            "outputs": tuple(custody),
        }
    return verified


def read_owned_compact(base_fd, log_relative, execroot_relative, invocation_id, selected, decode_zstd):
    """Use the guarded caller's decoder over the exact owned compressed FD.

    decode_zstd is a context manager factory accepting that open binary
    stream. The context must verify complete decoder EOF/success, bound
    its zstd window and time, and retire its child on both outcomes.
    """
    with open_owned_file(base_fd, log_relative) as (compressed, info):
        if not 0 < info.st_size <= MAX_COMPRESSED_BYTES:
            reject(Reason.COMPRESSED_BYTE_LIMIT)
        with decode_zstd(compressed) as stream:
            matches = read_compact(stream, invocation_id, selected)
    return verify_materialized(base_fd, execroot_relative, selected, matches)
