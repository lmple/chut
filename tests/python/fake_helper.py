"""A stand-in for the helper: a test reads its commands and chooses its output.

The script starts this file as a program. It then only passes bytes between its own input and
output and the test.
"""

import json
import os
import select
import socket
import sys
import threading
import time
from pathlib import Path
from types import TracebackType
from typing import Any, Self

from waiting import LIMIT, wait_until


class FakeHelper:
    """The test's side."""

    def __init__(self, state: Path) -> None:
        """Prepare a state directory in which the program finds this test."""
        self.state = state
        self.commands: list[dict[str, Any]] = []
        self.starts = 0
        self.stopped = False
        self._connection: socket.socket
        state.mkdir()
        self._listener = socket.create_server(("127.0.0.1", 0))
        self._listener.settimeout(LIMIT)
        (state / "port").write_text(str(self._listener.getsockname()[1]))
        self.program = state / "program"
        # The Python of the tests, because the one WeeChat uses may lack a module.
        self.program.write_text(f'#!/bin/sh\nexec {sys.executable} {__file__} "$@"\n')
        self.program.chmod(0o700)

    def __enter__(self) -> Self:
        """Wait for programs."""
        threading.Thread(target=self._accept, daemon=True).start()
        return self

    def __exit__(
        self,
        kind: type[BaseException] | None,
        error: BaseException | None,
        trace: TracebackType | None,
    ) -> None:
        """Let the program end, if there is one."""
        self._listener.close()
        if self.starts:
            self._connection.close()

    def be_deaf(self) -> None:
        """Do not read commands after the next start, until `listen`."""
        (self.state / "deaf").touch()

    def listen(self) -> None:
        """Read commands again."""
        (self.state / "deaf").unlink()

    def close_input(self) -> None:
        """Go on running, but never read commands again."""
        (self.state / "closed").touch()

    def _accept(self) -> None:
        while True:
            try:
                connection, _ = self._listener.accept()
            except OSError:
                return
            self._connection = connection
            self.stopped = False
            self.starts += 1
            threading.Thread(target=self._read, args=(connection,), daemon=True).start()

    def _read(self, connection: socket.socket) -> None:
        try:
            with connection.makefile("rb") as lines:
                for line in lines:
                    self.commands.append(json.loads(line))
        except (OSError, ValueError):
            pass
        self.stopped = True

    def raw(self, data: bytes) -> None:
        """Write bytes to the program's output."""
        self._connection.sendall(data)

    def emit(self, kind: str, **fields: object) -> None:
        """Write one event."""
        self.raw(json.dumps({"type": kind, **fields}).encode() + b"\n")

    def hello(self, starts: int = 1) -> None:
        """Wait for the script's hello, and answer it."""
        wait_until(lambda: self.starts == starts and self.sent("hello"), "hello from the script")
        self.emit("hello", v=1, fingerprint="ab" * 32)

    def end(self) -> None:
        """Let the program exit."""
        self._connection.shutdown(socket.SHUT_RDWR)

    def sent(self, kind: str) -> list[dict[str, Any]]:
        """Return the commands of a type received so far."""
        return [command for command in self.commands if command["type"] == kind]

    def wait_for_command(self, **command: object) -> None:
        """Wait until exactly this command was received."""
        wait_until(lambda: command in self.commands, f"{command} at the helper")


def _pass_commands(state: Path, connection: socket.socket) -> None:
    while True:
        while (state / "deaf").exists():
            time.sleep(0.01)
        # Not a blocking read, so that a test can still change its mind.
        if select.select([0], [], [], 0.01)[0]:
            data = os.read(0, 65536)
            if not data:
                break
            connection.sendall(data)
        if (state / "closed").exists():
            os.close(0)
            (state / "closed").unlink()
            return
    if (farewell := state / "farewell").exists():
        os.write(1, farewell.read_bytes())
    os._exit(0)


def _main() -> None:
    state = Path(sys.argv[sys.argv.index("--state-dir") + 1])
    (state / "arguments").write_text("\n".join(sys.argv[1:]))
    connection = socket.create_connection(("127.0.0.1", int((state / "port").read_text())))
    threading.Thread(target=_pass_commands, args=(state, connection), daemon=True).start()
    while data := connection.recv(65536):
        view = memoryview(data)
        while view:
            view = view[os.write(1, view) :]
    os._exit(3)


if __name__ == "__main__":
    _main()
