"""Bounded fd-relative manifest for a supervised bootstrap publication."""
from __future__ import annotations

import hashlib
import os
import stat

from .output_custody import DIRECTORY_FLAGS


MAX_ENTRIES = 65_536
MAX_METADATA_BYTES = 16 << 20
MAX_FILE_BYTES = 8 << 30
MAX_PATH_BYTES = 4096
MAX_DEPTH = 64


def _stamp(info):
    return (info.st_dev, info.st_ino, info.st_mode, info.st_uid, info.st_size,
            info.st_mtime_ns, info.st_ctime_ns)


def _read_file(fd, info):
    remaining = info.st_size
    digest = hashlib.sha256()
    header = b""
    while remaining:
        block = os.read(fd, min(64 << 10, remaining))
        if not block:
            raise RuntimeError("bootstrap publication file shrank")
        if len(header) < 20:
            header += block[:20 - len(header)]
        remaining -= len(block)
        digest.update(block)
    if os.read(fd, 1) or _stamp(os.fstat(fd)) != _stamp(info):
        raise RuntimeError("bootstrap publication file changed during read")
    return digest.hexdigest(), header


def collect_publication_manifest(active, rows, primary, primary_size, marker):
    """Return typed physical rows and the verified primary's frame and header."""
    declared = {}
    for row in rows:
        node = declared
        for part in row["path"].split("/")[1:]:
            node = node.setdefault(part, {})
        node[""] = row["physical_kind"], row.get("kind")

    manifest = []
    metadata_bytes = file_bytes = 0
    primary_file = None

    def walk(fd, directory, node, prefix, depth, ordinary_directory=False):
        nonlocal metadata_bytes, file_bytes, primary_file
        physical_kind, declared_kind = node.get("", (None, None)) if node is not None else (None, None)
        owns_subtree = node is None or physical_kind == "directory"
        ordinary_directory = ordinary_directory or declared_kind == "directory"
        with os.scandir(fd) as entries:
            for entry in entries:
                name = entry.name
                if not prefix and name == marker:
                    control = os.stat(name, dir_fd=fd, follow_symlinks=False)
                    if not stat.S_ISDIR(control.st_mode) or (control.st_dev, control.st_uid) != (
                        directory.st_dev, directory.st_uid,
                    ):
                        raise RuntimeError("stage output configuration claims are not an owned directory")
                    continue
                child = None if node is None else node.get(name)
                if child is None and not owns_subtree:
                    raise RuntimeError("physical stage output is outside the publication inventory")
                relative = f"{prefix}/{name}" if prefix else name
                path_bytes = len(os.fsencode(relative))
                metadata_bytes += path_bytes
                if (len(manifest) >= MAX_ENTRIES or depth > MAX_DEPTH or path_bytes > MAX_PATH_BYTES
                        or metadata_bytes > MAX_METADATA_BYTES):
                    raise RuntimeError("bootstrap publication metadata limit")
                info = os.stat(name, dir_fd=fd, follow_symlinks=False)
                if (info.st_dev, info.st_uid) != (directory.st_dev, directory.st_uid):
                    raise RuntimeError("foreign bootstrap publication entry")
                if stat.S_ISDIR(info.st_mode):
                    kind = "directory"
                elif stat.S_ISREG(info.st_mode):
                    kind = "file"
                elif stat.S_ISLNK(info.st_mode):
                    if ordinary_directory:
                        raise RuntimeError("published ordinary directory contains a symlink")
                    kind = "symlink"
                else:
                    raise RuntimeError("unsupported bootstrap publication entry type")
                if child is not None and kind != child.get("", ("directory", None))[0]:
                    raise RuntimeError("physical stage output is outside the publication inventory")

                row = {"path": relative, "type": kind, "mode": oct(stat.S_IMODE(info.st_mode)),
                       "symlink_target": None, "digest": None, "size": None}
                manifest.append(row)
                if kind == "directory":
                    child_fd = os.open(name, DIRECTORY_FLAGS, dir_fd=fd)
                    try:
                        if _stamp(os.fstat(child_fd)) != _stamp(info):
                            raise RuntimeError("bootstrap publication directory changed before read")
                        walk(child_fd, info, child, relative, depth + 1, ordinary_directory)
                    finally:
                        os.close(child_fd)
                elif kind == "file":
                    if relative == primary and info.st_size != primary_size:
                        raise ValueError("executable size differs from its reviewed receipt")
                    file_bytes += info.st_size
                    if file_bytes > MAX_FILE_BYTES:
                        raise RuntimeError("bootstrap publication file byte limit")
                    file_fd = os.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC,
                                      dir_fd=fd)
                    try:
                        if _stamp(os.fstat(file_fd)) != _stamp(info):
                            raise RuntimeError("bootstrap publication file changed before read")
                        row["digest"], header = _read_file(file_fd, info)
                    finally:
                        os.close(file_fd)
                    row["size"] = info.st_size
                    if relative == primary:
                        primary_file = info, header
                else:
                    metadata_bytes += info.st_size
                    if info.st_size > MAX_PATH_BYTES or metadata_bytes > MAX_METADATA_BYTES:
                        raise RuntimeError("bootstrap publication symlink byte limit")
                    target = os.readlink(name, dir_fd=fd)
                    if len(os.fsencode(target)) != info.st_size:
                        raise RuntimeError("bootstrap publication symlink changed during read")
                    row["symlink_target"] = target
                if _stamp(os.stat(name, dir_fd=fd, follow_symlinks=False)) != _stamp(info):
                    raise RuntimeError("bootstrap publication entry changed during read")
        if _stamp(os.fstat(fd)) != _stamp(directory):
            raise RuntimeError("bootstrap publication directory changed during read")

    root = os.open(active, DIRECTORY_FLAGS)
    try:
        info = os.fstat(root)
        if info.st_uid != os.geteuid():
            raise RuntimeError("foreign bootstrap publication root")
        walk(root, info, declared, "", 1)
        if _stamp(active.lstat()) != _stamp(info):
            raise RuntimeError("bootstrap publication root changed during read")
    finally:
        os.close(root)
    if primary_file is None:
        raise RuntimeError("bootstrap publication has no regular selected executable")
    return sorted(manifest, key=lambda row: (row["path"], row["type"])), primary_file
