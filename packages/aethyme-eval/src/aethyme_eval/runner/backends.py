"""Pick a backend by name; all three give the runner the same trial record."""

from __future__ import annotations

from pathlib import Path

from .backend_chau7 import Chau7Backend
from .backend_fake import FakeBackend
from .backend_headless import HeadlessBackend
from .chau7 import Chau7Error
from .model import SuiteError


def make_backend(name: str, suite, directory: Path, chau7_config=None):
    if name == "headless":
        return HeadlessBackend()
    if name == "fake":
        return FakeBackend(suite.fake if suite else {}, directory / "fake-home")
    try:
        return Chau7Backend(chau7_config)
    except Chau7Error as error:
        raise SuiteError(str(error)) from error
