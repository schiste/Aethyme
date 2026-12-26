"""Measurement identity. Never open a path from a report."""

import json
import os
import re
import stat


def _private(info, kind):
    if not kind(info.st_mode) or info.st_uid != os.geteuid() or info.st_mode & 0o077:
        raise ValueError("unsafe capture evidence")


def enabled(ledger):
    try:
        info = os.lstat(f"{ledger}.captures")
    except FileNotFoundError:
        return False
    _private(info, stat.S_ISDIR)
    return True


def read(ledger, key, action, binding):
    """Match the whole imported payload against the independent host record."""
    try:
        directory = os.open(f"{ledger}.captures", os.O_DIRECTORY | os.O_NOFOLLOW)
        try:
            _private(os.fstat(directory), stat.S_ISDIR)
            fd = os.open(
                f"{key}.{action}.json", os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=directory
            )
            with os.fdopen(fd, "rb") as stream:
                _private(os.fstat(fd), stat.S_ISREG)
                raw = stream.read(4097)
                if len(raw) > 4096:
                    raise ValueError("oversized capture")
                record = json.loads(raw)
        finally:
            os.close(directory)
    except (OSError, ValueError) as error:
        raise ValueError("capture unavailable") from error
    if (
        not isinstance(record, dict)
        or record.get("binding") != binding
        or not isinstance(record.get("capture_id"), str)
        or not re.fullmatch("[0-9a-f]{32}", record["capture_id"])
    ):
        raise ValueError("invalid or mismatched capture")
    return record["capture_id"]


def canonical(value):
    """Treat integral JSON floats like their integer equivalents, including -0.0."""
    if type(value) is float and value.is_integer():
        return int(value)
    if isinstance(value, dict):
        return {key: canonical(item) for key, item in value.items()}
    if isinstance(value, (tuple, list)):
        return [canonical(item) for item in value]
    return value
