"""A small IRC server for tests. It records every line and can lie."""

import contextlib
import socket
import threading
from collections.abc import Callable
from dataclasses import dataclass, field
from types import TracebackType
from typing import Self

from waiting import wait_until


@dataclass(eq=False)
class Client:
    """A connected program."""

    connection: socket.socket
    nick: str = "*"
    echo: bool = False
    registered: bool = False
    monitored: set[str] = field(default_factory=set)

    def send(self, line: str) -> None:
        """Send one line. A client that has just gone is no error."""
        try:
            self.connection.sendall(line.encode("utf-8", "surrogateescape") + b"\r\n")
        except OSError:
            self.registered = False

    def close(self) -> None:
        """End the connection, also for the thread that reads from it."""
        with contextlib.suppress(OSError):
            self.connection.shutdown(socket.SHUT_RDWR)
        self.connection.close()


class IrcServer:
    """Serves programs and invented users. All of them are in the same channel."""

    def __init__(self, *, monitor: bool = True, echo: bool = False) -> None:
        """Choose what the server can do."""
        self.monitor = monitor
        self.echo = echo
        self.received: list[tuple[str, str]] = []
        self.users: set[str] = set()
        self.clients: list[Client] = []
        # What becomes of a text, given its sender. A test can lose, repeat or replace it.
        self.change: Callable[[str, str], list[str]] = lambda _sender, text: [text]
        self._lock = threading.RLock()
        self._socket = socket.create_server(("127.0.0.1", 0))
        self.port: int = self._socket.getsockname()[1]

    def __enter__(self) -> Self:
        """Start serving."""
        threading.Thread(target=self._accept, daemon=True).start()
        return self

    def __exit__(
        self,
        kind: type[BaseException] | None,
        error: BaseException | None,
        trace: TracebackType | None,
    ) -> None:
        """Close all connections."""
        self._socket.close()
        self.disconnect()

    # What a test can do.

    def appear(self, nick: str) -> None:
        """Let an invented user come online."""
        with self._lock:
            self.users.add(nick)
            self._tell_monitors(nick, "730")

    def leave(self, nick: str) -> None:
        """Let an invented user quit."""
        with self._lock:
            self.users.discard(nick)
            self.everyone(f":{nick}!u@host QUIT :gone")
            self._tell_monitors(nick, "731")

    def rename(self, old: str, new: str) -> None:
        """Let an invented user change nick."""
        with self._lock:
            self.users.discard(old)
            self.users.add(new)
            self.everyone(f":{old}!u@host NICK :{new}")
            self._tell_monitors(old, "731")
            self._tell_monitors(new, "730")

    def say(self, sender: str, target: str, text: str) -> None:
        """Send a message to all programs with that nick."""
        self.everyone(f":{sender}!u@host PRIVMSG {target} :{text}")

    def everyone(self, line: str) -> None:
        """Send a line to every program."""
        with self._lock:
            for client in self.clients:
                client.send(line)

    def disconnect(self) -> None:
        """Drop all programs."""
        with self._lock:
            for client in self.clients:
                client.close()
            self.clients.clear()

    def messages(self) -> list[str]:
        """Return the PRIVMSG and NOTICE lines received so far, in any spelling."""
        with self._lock:
            lines = [line for _, line in self.received]
        return [line for line in lines if {"PRIVMSG", "NOTICE"} & set(line.upper().split(" ")[:3])]

    def wait_for_message(self, line: str) -> None:
        """Wait until exactly this line was received."""
        wait_until(lambda: line in self.messages(), f"{line!r} at the server")

    # Serving.

    def _accept(self) -> None:
        while True:
            try:
                connection, _ = self._socket.accept()
            except OSError:
                return
            client = Client(connection)
            with self._lock:
                self.clients.append(client)
            threading.Thread(target=self._serve, args=(client,), daemon=True).start()

    def _serve(self, client: Client) -> None:
        try:
            with client.connection.makefile("rb") as lines:
                for raw in lines:
                    line = raw.decode("utf-8", "surrogateescape").rstrip("\r\n")
                    with self._lock:
                        self.received.append((client.nick, line))
                        self._answer(client, line)
        except (OSError, ValueError):
            pass
        with self._lock:
            if client in self.clients:
                self.clients.remove(client)
                self.everyone(f":{client.nick}!u@host QUIT :gone")
                self._tell_monitors(client.nick, "731")

    def _online(self) -> dict[str, str]:
        names = self.users | {client.nick for client in self.clients if client.registered}
        return {name.lower(): name for name in names}

    def _tell_monitors(self, nick: str, numeric: str) -> None:
        for client in self.clients:
            if nick.lower() in client.monitored:
                client.send(f":server {numeric} {client.nick} :{nick}")

    def _answer(self, client: Client, line: str) -> None:
        if line.startswith("@"):
            line = line.partition(" ")[2]
        command, _, rest = line.partition(" ")
        first = rest.partition(" ")[0]
        match command.upper():
            case "CAP" if first == "LS":
                echo = " echo-message" if self.echo else ""
                client.send(f":server CAP * LS :message-tags server-time{echo}")
            case "CAP" if first == "REQ":
                client.echo = "echo-message" in rest
                client.send(f":server CAP * ACK :{rest.partition(':')[2]}")
            case "NICK":
                new = rest.removeprefix(":")
                if client.registered:
                    self.everyone(f":{client.nick}!u@host NICK :{new}")
                    self._tell_monitors(client.nick, "731")
                    self._tell_monitors(new, "730")
                client.nick = new
            case "USER":
                self._welcome(client)
            case "PING":
                client.send(f":server PONG server {rest}")
            case "MONITOR" if first == "+":
                for name in rest.partition(" ")[2].split(","):
                    client.monitored.add(name.lower())
                    known = name.lower() in self._online()
                    client.send(f":server {'730' if known else '731'} {client.nick} :{name}")
            case "ISON":
                asked = rest.removeprefix(":").split()
                there = [name for name in asked if name.lower() in self._online()]
                client.send(f":server 303 {client.nick} :{' '.join(there)}")
            case "JOIN":
                self.everyone(f":{client.nick}!u@host JOIN {first}")
                client.send(
                    f":server 353 {client.nick} = {first} :{' '.join(self._online().values())}"
                )
                client.send(f":server 366 {client.nick} {first} :end")
            case "PRIVMSG" | "NOTICE":
                self._deliver(client, command.upper(), first, rest.partition(" ")[2])
            case "QUIT":
                client.close()

    def _welcome(self, client: Client) -> None:
        client.registered = True
        monitor = " MONITOR=100" if self.monitor else ""
        client.send(f":server 001 {client.nick} :hello")
        client.send(f":server 005 {client.nick} CASEMAPPING=rfc1459{monitor} :are supported")
        client.send(f":server 376 {client.nick} :end")
        self._tell_monitors(client.nick, "730")

    def _deliver(self, client: Client, command: str, targets: str, text: str) -> None:
        for target in targets.split(","):
            line = f":{client.nick}!u@host {command} {target} {text}"
            if client.echo:
                client.send(line)
            if not target.startswith("#") and target.lower() not in self._online():
                client.send(f":server 401 {client.nick} {target} :No such nick")
            texts = self.change(client.nick, text.removeprefix(":"))
            for other in self.clients:
                if other is not client and target.lower() in {other.nick.lower(), "#chan"}:
                    for changed in texts:
                        other.send(f":{client.nick}!u@host {command} {target} :{changed}")
