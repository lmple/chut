"""Fixtures for the tests with real WeeChats."""

import sys
from collections.abc import Iterator
from pathlib import Path
from types import ModuleType

import pytest

# chut.py imports it, and the parts that are tested here do not use it.
sys.modules["weechat"] = ModuleType("weechat")

from fake_helper import FakeHelper  # noqa: E402
from irc_server import IrcServer  # noqa: E402
from weechat_driver import WeeChat  # noqa: E402


@pytest.fixture
def server() -> Iterator[IrcServer]:
    """Run an IRC server that knows MONITOR and has the peer online."""
    with IrcServer() as running:
        running.appear("peer")
        yield running


@pytest.fixture
def helper(tmp_path: Path) -> Iterator[FakeHelper]:
    """Provide a stand-in for the helper, controlled by the test."""
    with FakeHelper(tmp_path / "fake") as waiting:
        yield waiting


@pytest.fixture
def weechat(tmp_path: Path, server: IrcServer) -> Iterator[WeeChat]:
    """Run a WeeChat with chut.py, connected to the server."""
    with WeeChat(tmp_path / "me", server) as running:
        yield running
