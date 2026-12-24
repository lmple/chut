"""Runs a real WeeChat without a window."""

import json
import os
import shutil
import socket
import subprocess
from pathlib import Path
from types import TracebackType
from typing import Any, Self

from fake_helper import FakeHelper
from irc_server import IrcServer
from waiting import LIMIT, wait_until

ROOT = Path(__file__).parents[2]
PROGRAMS = ROOT / "target" / "debug"
CHUT = "python.chut"


class WeeChat:
    """A WeeChat with its own home directory, driven through the probe."""

    def __init__(
        self,
        home: Path,
        server: IrcServer,
        *,
        nick: str = "me",
        script: str | None = (ROOT / "chut.py").read_text(),
    ) -> None:
        """Prepare the home directory. `script` can be a changed chut.py, or none."""
        self.home = home
        self.server = server
        self.nick = nick
        self.state = home / ".local" / "state" / "chut"
        scripts = home / "python" / "autoload"
        scripts.mkdir(parents=True)
        shutil.copy(Path(__file__).with_name("probe.py"), scripts)
        if script is not None:
            (scripts / "chut.py").write_text(script)
        self._listener = socket.create_server(("127.0.0.1", 0))
        self._listener.settimeout(LIMIT)
        self.process: subprocess.Popen[bytes]

    def __enter__(self) -> Self:
        """Start it, and wait until it is connected."""
        self.start()
        return self

    def __exit__(
        self,
        kind: type[BaseException] | None,
        error: BaseException | None,
        trace: TracebackType | None,
    ) -> None:
        """Leave nothing running."""
        if self.process.poll() is None:
            self.quit()
        self._connection.close()
        self._listener.close()

    def start(self) -> None:
        """Start WeeChat, for the first time or again."""
        assert (PROGRAMS / "chut").exists(), "run cargo build first"
        address = f"127.0.0.1/{self.server.port}"
        first = not (self.home / "weechat.conf").exists()
        run = [
            f"/server add t {address} -notls -nicks={self.nick}",
            "/set irc.server.t.anti_flood 0",
            "/set irc.server.t.autorejoin on",
        ]
        arguments = [part for line in (run if first else []) for part in ("-r", line)]
        # Neither the user's identity nor their settings are ever used.
        environment = {
            "HOME": str(self.home),
            "PATH": f"{PROGRAMS}:/usr/bin:/bin",
            "LANG": "C.UTF-8",
            "TMPDIR": os.environ.get("TMPDIR", "/tmp"),
            "PROBE_PORT": str(self._listener.getsockname()[1]),
        }
        with (self.home / "output").open("ab") as output:
            self.process = subprocess.Popen(
                ["weechat-headless", "--stdout", "--dir", str(self.home), *arguments],
                env=environment,
                stdin=subprocess.DEVNULL,
                stdout=output,
                stderr=output,
            )
        self.accept_probe()
        self.connect()

    def accept_probe(self) -> None:
        """Wait for the probe, after a start or an upgrade."""
        self._connection, _ = self._listener.accept()
        self._connection.settimeout(LIMIT)
        self._answers = self._connection.makefile("rb")

    def connect(self) -> None:
        """Connect to the server."""
        self.command("/connect t")
        wait_until(self._is_connected, "a connection to the IRC server")

    def _is_connected(self) -> bool:
        lines = self.lines("irc.server.t")
        return any("are supported" in line["message"] for line in lines) and any(
            client.nick == self.nick and client.registered for client in self.server.clients
        )

    def _ask(self, **request: str) -> Any:  # noqa: ANN401
        self._connection.sendall(json.dumps(request).encode() + b"\n")
        return json.loads(self._answers.readline())

    def command(self, text: str, buffer: str = "core.weechat") -> None:
        """Run a command in a buffer."""
        self._ask(do="command", buffer=buffer, text=text)

    def type(self, text: str, buffer: str = CHUT) -> str:
        """Enter text in a buffer, and return what is left in its input line."""
        left: str = self._ask(do="type", buffer=buffer, text=text)
        return left

    def lines(self, buffer: str = CHUT) -> list[dict[str, str]]:
        """Return prefix, message and tags without colours, and the raw message."""
        lines: list[dict[str, str]] = self._ask(do="lines", buffer=buffer)
        return lines

    def buffers(self) -> list[str]:
        """Return the names of all buffers."""
        names: list[str] = self._ask(do="buffers")
        return names

    def get(self, name: str, buffer: str = CHUT) -> str:
        """Return a property of a buffer."""
        value: str = self._ask(do="get", buffer=buffer, property=name)
        return value

    def shown(self, text: str, buffer: str = CHUT) -> int:
        """Count the lines of a buffer that contain a text."""
        return sum(text in line["message"] for line in self.lines(buffer))

    def wait_for(self, text: str, buffer: str = CHUT, limit: float | None = None) -> None:
        """Wait until a buffer shows a text."""
        try:
            wait_until(lambda: self.shown(text, buffer), "", limit)
        except AssertionError:
            seen = "\n".join(line["message"] for line in self.lines(buffer))
            raise AssertionError(f"{text!r} is not shown in {buffer}, only:\n{seen}") from None

    def use(self, helper: FakeHelper, peer: str = "peer") -> None:
        """Set the peer, with the stand-in as the helper, and wait until it runs."""
        self.command(f"/set plugins.var.python.chut.helper {helper.program}")
        self.command(f"/set plugins.var.python.chut.state_dir {helper.state}")
        self.command(f"/chut peer t {peer}")
        helper.hello()

    def children(self) -> list[int]:
        """Return the helpers that WeeChat has started. It has other children as well."""
        path = Path(f"/proc/{self.process.pid}/task/{self.process.pid}/children")
        return [
            int(number)
            for number in path.read_text().split()
            if b"\0helper\0" in Path(f"/proc/{number}/cmdline").read_bytes()
        ]

    def chut(self, *arguments: str, text: str = "") -> str:
        """Run the real program by hand on this WeeChat's state directory."""
        run = subprocess.run(
            [PROGRAMS / "chut", *arguments, "--state-dir", self.state],
            input=text.encode(),
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            timeout=LIMIT,
            check=False,
        )
        return run.stdout.decode()

    def quit(self) -> None:
        """Quit like a user, and wait for the end."""
        self._connection.sendall(b'{"do":"command","buffer":"core.weechat","text":"/quit"}\n')
        try:
            self.process.wait(LIMIT)
        except subprocess.TimeoutExpired:
            self.process.kill()
            self.process.wait()
            raise

    def upgrade(self) -> None:
        """Run /upgrade, after which the same process begins anew."""
        self._connection.sendall(b'{"do":"command","buffer":"core.weechat","text":"/upgrade"}\n')
        self.accept_probe()

    def files_with(self, text: str) -> list[str]:
        """Return the files below the home directory, except scripts, that contain a text."""
        scripts = self.home / "python"
        files = [
            path
            for path in self.home.rglob("*")
            if path.is_file() and not path.is_relative_to(scripts)
        ]
        return [str(path) for path in files if text.encode() in path.read_bytes()]
