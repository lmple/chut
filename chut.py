"""chut: end-to-end encrypted 1:1 chat over IRC, for WeeChat.

This script shows the chat and passes lines between IRC and the program `chut`, which holds
all keys. It never sees a key itself. The rules are in openspec/specs/weechat-script/.
"""

import contextlib
import functools
import json
import os
import re
import select
import subprocess
import time
import traceback
import unicodedata
from collections.abc import Callable
from dataclasses import dataclass, field, replace
from enum import Enum, auto
from pathlib import Path
from typing import Any, Final, Self

import weechat as w

# --- Text -------------------------------------------------------------------------------------

# Bold, colour, hex colour, reset, reverse, italic, strikethrough and underline in IRC.
FORMATS: Final = frozenset("\x02\x03\x04\x0f\x16\x1d\x1e\x1f")

# Characters that change the direction of the text around them.
DIRECTIONS: Final = frozenset(
    map(chr, [0x061C, 0x200E, 0x200F, *range(0x202A, 0x202F), *range(0x2066, 0x206A)])
)


def _visible(character: str) -> str:
    if character == "\t":
        return "    "
    # Cs are halves of characters, which cannot be printed.
    if character in DIRECTIONS or unicodedata.category(character) in {"Cc", "Cs"}:
        return f"<U+{ord(character):04X}>"
    return character


def safe(text: str) -> str:
    """Make text from outside safe to show in one line."""
    return "".join(map(_visible, text))


def chat_lines(text: str) -> list[str]:
    """Split chat into lines that are safe to show, with IRC formatting left in them."""
    return [
        "".join(character if character in FORMATS else _visible(character) for character in line)
        for line in text.replace("\r\n", "\n").split("\n")
    ]


# --- IRC --------------------------------------------------------------------------------------

_SENDABLE: Final = re.compile(r"chut1:[A-Za-z0-9_-]{16}:[0-9]{1,2}:[0-9]{1,2}:[A-Za-z0-9_-]+")
_RECEIVED: Final = re.compile(r"chut[0-9]+:")
_NICK: Final = re.compile(r"[^\s,.:!@%*?#&+~$]+")
_FOLD: Final = str.maketrans("ABCDEFGHIJKLMNOPQRSTUVWXYZ[]\\~", "abcdefghijklmnopqrstuvwxyz{}|^")

# A line of IRC has at most 512 bytes.
_MAX_FRAME: Final = 512

# Each change is a name to guard, and the server can invent them.
_MAX_CHANGES: Final = 100


def is_sendable(text: str) -> bool:
    """Say whether this is a frame as the helper makes them, and nothing else (WEE-5)."""
    return len(text) <= _MAX_FRAME and _SENDABLE.fullmatch(text) is not None


def is_frame(text: str) -> bool:
    """Say whether a received line is for the helper, which reports what is wrong with it."""
    return _RECEIVED.match(text) is not None


def is_nick(text: str) -> bool:
    """Say whether this can be one nick, and not a channel, a list or a mask."""
    return _NICK.fullmatch(text) is not None


def fold(nick: str) -> str:
    """Return the form in which servers compare nicks."""
    return nick.translate(_FOLD)


# CPRIVMSG and CNOTICE exist on some servers, for operators of a channel.
_MESSAGES: Final = ("PRIVMSG", "NOTICE", "CPRIVMSG", "CNOTICE")


def _targets(line: str) -> list[str]:
    """Return the folded targets of a message, or none if it is not one or cannot be read."""
    if any(character in line for character in "\r\n\0"):
        return []
    rest = line.lstrip(" ")
    for mark in "@:":  # Tags, then the prefix.
        if rest.startswith(mark):
            rest = rest.partition(" ")[2].lstrip(" ")
    command, _, rest = rest.partition(" ")
    if command.upper() not in _MESSAGES:
        return []
    return _names(rest.lstrip(" ").removeprefix(":").partition(" ")[0])


def _names(targets: str) -> list[str]:
    # @#chan means the operators of a channel, and nick!user@host only one nick.
    names = (re.split("[!@%]", target.lstrip("@+%"))[0] for target in targets.split(","))
    return [fold(name) for name in names if name]


def must_stop(line: str, guarded: frozenset[str], sending: str | None) -> bool:
    """Decide whether the guard stops a message on its way to the server (WEE-15).

    `sending` is the line that the script itself is sending. What cannot be read is stopped.
    """
    if not guarded or line == sending:
        return False
    targets = _targets(line)
    return not targets or not guarded.isdisjoint(targets)


# The commands of WeeChat that write to someone. /say is an alias of /msg.
_WRITING: Final = ("msg", "query", "notice", "ctcp", "dcc", "me", "quote")
_QUOTE: Final = re.compile(r"/quote +(?:-server +[^ ]+ +)?(.*)", re.DOTALL | re.IGNORECASE)


def command_targets(text: str, server: str, here: str) -> tuple[str, list[str]]:
    """Return the server and the folded names that a command of WeeChat writes to (WEE-16).

    `server` and `here` are those of the buffer in which it is entered.
    """
    name, *words = [word for word in text.split(" ") if word]
    while words and words[0].startswith("-"):
        if words.pop(0).lower() == "-server" and words:
            server = words.pop(0)
    match name.removeprefix("/"), words:
        case "me" | "say", _:
            return server, _names(here)
        case ("msg" | "notice" | "ctcp", [first, *_]) | ("query", [first, _, *_]):
            return server, _names(here if first == "*" else first)
        case "dcc", ["chat" | "send", first, *_]:
            return server, _names(first)
        case "quote", _ if raw := _QUOTE.fullmatch(text):
            # Some servers take a carriage return for a line end. WeeChat then calls no modifier
            # with a name that the second check could know.
            return server, [name for line in re.split("[\r\n]", raw[1]) for name in _targets(line)]
    return server, []


@dataclass(frozen=True)
class Peer:
    """Who the peer is on IRC, and whether they are there (WEE-2, WEE-7)."""

    saved: str
    nick: str
    guarded: frozenset[str]
    connected: bool = False
    # What WeeChat says about the saved nick.
    absent: bool = False
    # A frame arrived since then. Without meaning while they are not absent.
    heard: bool = False
    changes: int = 0

    @classmethod
    def saved_as(cls, nick: str) -> Self:
        """Start with the nick from the settings."""
        return cls(nick, nick, frozenset({fold(nick)}))

    @property
    def following(self) -> bool:
        """Whether another nick than the saved one is in use."""
        return fold(self.nick) != fold(self.saved)

    @property
    def reachable(self) -> bool:
        """Whether lines can be sent."""
        return self.connected and (self.following or self.heard or not self.absent)

    @property
    def away(self) -> bool:
        """Whether the peer is the only reason not to send."""
        return self.connected and not self.reachable

    @property
    def gave_up(self) -> bool:
        """Whether there were too many nick changes to follow."""
        return self.changes > _MAX_CHANGES

    def is_peer(self, nick: str) -> bool:
        """Say whether this is the nick in use."""
        return fold(nick) == fold(self.nick)

    def server_connected(self) -> Self:
        """Forget old news, because WeeChat asks again."""
        return replace(self, connected=True, absent=False)

    def server_disconnected(self) -> Self:
        """Stop sending."""
        return replace(self, connected=False)

    def went_offline(self) -> Self:
        """Note that WeeChat reports the saved nick as gone."""
        return replace(self, absent=True, heard=False)

    def came_online(self) -> Self:
        """Note that WeeChat reports the saved nick, and return to it."""
        return replace(self, nick=self.saved, absent=False)

    def heard_from(self) -> Self:
        """Note a frame of the peer."""
        return replace(self, heard=True)

    def is_gone(self, nick: str) -> Self:
        """Note that a nick has quit, or that the server does not know it.

        This ends following. For the saved nick it does not mean offline: if WeeChat has not
        reported that, it would never report the return either.
        """
        if not self.is_peer(nick):
            return self
        return replace(self, nick=self.saved, heard=False)

    def renamed(self, old: str, new: str) -> Self:
        """Follow the peer to a new nick, and go on guarding the old one."""
        if not self.is_peer(old):
            return self
        changes = self.changes + 1
        if fold(new) == fold(self.saved):
            return replace(self.came_online(), changes=changes)
        if changes > _MAX_CHANGES or not is_nick(new):
            return replace(self, nick=self.saved, heard=False, changes=changes)
        guarded = self.guarded | {fold(new)}
        return replace(self, nick=new, changes=changes, guarded=guarded)


# --- The helper's output ----------------------------------------------------------------------

# The helper's limit for one line, without the line break (API-1).
MAX_LINE: Final = 65536

_NoneType: Final = type(None)
_FIELDS: Final[dict[str, dict[str, tuple[type, ...]]]] = {
    "hello": {"v": (int,), "fingerprint": (str,)},
    "pinned": {"fingerprint": (str,), "role": (str,)},
    "offer": {"fingerprint": (str,), "created": (int,)},
    "session": {"state": (str,), "epoch": (int, _NoneType), "chat_paused": (bool,)},
    "updated": {"epoch": (int,)},
    "chat": {"seq": (int,), "text": (str,), "late": (bool,)},
    "gap": {"count": (int,)},
    "chat_status": {"id": (int,), "status": (str,), "reason": (str, _NoneType)},
    "send_line": {"text": (str,)},
    "error": {"code": (str,), "message": (str,), "fatal": (bool,)},
}
_STATUSES: Final = ("queued", "sent", "refused")
_ROLES: Final = ("A", "B")

# What a new state is reported as, and its name in the title and the status.
# The script cannot tell whether the peer has started, or whether the lines are still on their way.
_ASKED: Final = (
    "Starting the session. Both of you must type /chut start, then it takes about a minute",
    "being started",
)
STATES: Final = {
    "none": ("There is no session", "none"),
    "waiting_for_offer": _ASKED,
    "offered": _ASKED,
    "welcoming": ("Waiting for your peer to confirm the new session", "being started"),
    "active": ("The session is active", "active"),
    "updating": (
        "The keys are being replaced. New messages wait until that is done",
        "keys are being replaced",
    ),
}


class BadOutputError(Exception):
    """The helper wrote something that it should not. The message never repeats it."""


def split_lines(pending: bytes, data: bytes) -> tuple[list[bytes], bytes]:
    """Return the complete lines, and the start of the next one."""
    *lines, rest = (pending + data).split(b"\n")
    if any(len(line) > MAX_LINE for line in [*lines, rest]):
        raise BadOutputError("a line is too long")
    return lines, rest


def read_event(line: bytes) -> dict[str, Any]:
    """Read an event and check its fields. The type is "unknown" if it is a new one."""
    try:
        event = json.loads(line.decode())
    except (ValueError, RecursionError):
        # Python's own message contains the line.
        raise BadOutputError("a line is not valid JSON") from None
    if not isinstance(event, dict) or not isinstance(event.get("type"), str):
        raise BadOutputError("a line is not an event") from None
    fields = _FIELDS.get(event["type"])
    if fields is None:
        return {"type": "unknown"}
    # The exact type, because a bool is an int as well.
    wrong = [name for name, types in fields.items() if type(event.get(name, ...)) not in types]
    if event["type"] == "chat_status" and event.get("status") not in _STATUSES:
        wrong.append("status")
    if event["type"] == "session" and event.get("state") not in tuple(STATES):
        wrong.append("state")
    # Only hello can leave it out, if no peer is pinned.
    if "role" in event and event["role"] not in _ROLES:
        wrong.append("role")
    if wrong:
        raise BadOutputError(f"{event['type']} has a wrong {wrong[0]}") from None
    return event


# --- What the user enters ---------------------------------------------------------------------

_COMMAND: Final = re.compile(r"/[A-Za-z0-9_-]+( [^\n]*)?")
_FINGERPRINT: Final = re.compile(r"[0-9a-f]{64}")
_ACTION: Final = "/me "
_MAX_RECALL: Final = 100


@dataclass(frozen=True)
class Chat:
    """Text for the peer."""

    text: str


class Entered(Enum):
    """Input that is not chat."""

    NOTHING = auto()
    # WeeChat runs it.
    COMMAND = auto()
    # It starts like a command, but WeeChat would treat it as text.
    UNCLEAR = auto()


def read_input(text: str) -> Chat | Entered:
    """Decide what the user means by a text in the chut buffer (WEE-12)."""
    if not text:
        return Entered.NOTHING
    if text.startswith("//"):
        return Chat(text[1:])
    if not text.startswith("/") or text.startswith(_ACTION):
        return Chat(text)
    return Entered.COMMAND if _COMMAND.fullmatch(text) else Entered.UNCLEAR


def action_of(text: str) -> str | None:
    """Return what someone does, if the chat is an action."""
    return text.removeprefix(_ACTION) if text.startswith(_ACTION) else None


class UsageError(Exception):
    """The user asked for something that is not possible. The message says why."""


@dataclass(frozen=True)
class Request:
    """A command of the user."""

    name: str
    values: tuple[str, ...] = ()


def read_command(arguments: str) -> Request:
    """Read the arguments of /chut (WEE-13)."""
    match arguments.split():
        case []:
            return Request("status")
        case ["start" | "rekey" | "restart" as name]:
            return Request(name)
        case ["guard", "on" | "off" as value]:
            return Request(f"guard {value}")
        case ["guard", *_]:
            raise UsageError("Use /chut guard on, or /chut guard off")
        case ["peer", server, nick] if is_nick(nick):
            return Request("peer", (server, nick))
        case ["peer", *_]:
            raise UsageError("Use /chut peer <server> <nick>")
        case ["pin", fingerprint] if _FINGERPRINT.fullmatch(fingerprint):
            return Request("pin", (fingerprint,))
        case ["pin", "-replace", fingerprint] if _FINGERPRINT.fullmatch(fingerprint):
            return Request("replace", (fingerprint,))
        case ["pin", *_]:
            raise UsageError(
                "Use /chut pin <fingerprint>. It has 64 digits, 0 to 9 and small a to f"
            )
        case _:
            raise UsageError("Unknown command. See /help chut")


@dataclass(frozen=True)
class Recall:
    """What the arrow keys bring back. WeeChat's own history can reach the disk (WEE-8)."""

    entries: tuple[str, ...] = ()
    # How many steps back from the unfinished text.
    back: int = 0
    draft: str = ""

    def add(self, text: str) -> Self:
        """Keep a text, and go back to the end."""
        entries = self.entries if self.entries[-1:] == (text,) else (*self.entries, text)
        return replace(self, entries=entries[-_MAX_RECALL:], back=0, draft="")

    def older(self, current: str) -> tuple[Self, str]:
        """Go one step back from what is in the input line now."""
        if self.back == len(self.entries):
            return self, current
        draft = current if self.back == 0 else self.draft
        return replace(self, back=self.back + 1, draft=draft), self.entries[-self.back - 1]

    def newer(self, current: str) -> tuple[Self, str]:
        """Go one step forward."""
        if self.back == 0:
            return self, current
        text = self.draft if self.back == 1 else self.entries[-self.back + 1]
        return replace(self, back=self.back - 1), text


# --- Messages ---------------------------------------------------------------------------------


@dataclass(frozen=True)
class Messages:
    """The user's messages that are neither sent nor refused, with what they wait for."""

    last: int = 0
    reasons: dict[int, str] = field(default_factory=dict)

    @property
    def open(self) -> tuple[int, ...]:
        """Their numbers, oldest first."""
        return tuple(self.reasons)

    @property
    def waiting(self) -> int:
        """How many there are."""
        return len(self.reasons)

    def enter(self) -> tuple[Self, int]:
        """Add a message, and return its number."""
        number = self.last + 1
        return replace(self, last=number, reasons={**self.reasons, number: ""}), number

    def _check(self, number: int) -> None:
        if number not in self.reasons:
            raise BadOutputError("chat_status is about an unknown message")

    def queued(self, number: int, reason: str) -> Self:
        """Note why a message waits."""
        self._check(number)
        return replace(self, reasons={**self.reasons, number: reason})

    def finished(self, number: int) -> Self:
        """Forget a message that was sent or refused."""
        self._check(number)
        reasons = {other: reason for other, reason in self.reasons.items() if other != number}
        return replace(self, reasons=reasons)

    def lost(self) -> Self:
        """Forget all, because the helper has ended."""
        return replace(self, reasons={})

    def summary(self, *, away: bool) -> str:
        """Say how many wait, and why. The helper knows only that nothing can be sent."""
        if not self.reasons:
            return ""
        reason = "your peer is offline" if away else self.reasons[min(self.reasons)]
        return f"{self.waiting} waiting" + (f": {reason}" if reason else "")


_UNITS: Final = ((86400, "day"), (3600, "hour"), (60, "minute"))


def age(created: int, now: int) -> str:
    """Say how old an offer is."""
    seconds = now - created
    for length, name in _UNITS:
        # Two days, but 47 hours: one day would hide almost another.
        if seconds >= (2 * length if name == "day" else length):
            count = seconds // length
            return f"{count} {name}{'' if count == 1 else 's'}"
    return "less than a minute"


# --- The helper as a program ------------------------------------------------------------------

# Commands that the helper has not read yet.
_MAX_UNSENT: Final = 1024 * 1024
_READ: Final = 65536
_STOP_SECONDS: Final = 2.0


class Helper:
    """The running program `chut helper`, which WeeChat never has to wait for."""

    def __init__(self, arguments: list[str]) -> None:
        """Start it. Raises OSError if that is not possible."""
        self._process = subprocess.Popen(
            arguments,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            # The helper reports errors as events, and WeeChat owns the terminal.
            stderr=subprocess.DEVNULL,
            bufsize=0,
            # Closing the terminal must not kill it before it has stopped cleanly.
            start_new_session=True,
        )
        assert self._process.stdin and self._process.stdout
        self._input = self._process.stdin
        self._output = self._process.stdout
        os.set_blocking(self._input.fileno(), False)
        self._pending = b""
        self._unsent = b""
        self._reading = w.hook_fd(self._output.fileno(), 1, 0, 0, "on_helper_output", "")
        self._writing = ""

    def send(self, command: dict[str, object]) -> None:
        """Send a command, now or as soon as the helper reads."""
        self._unsent += json.dumps(command).encode() + b"\n"
        if len(self._unsent) > _MAX_UNSENT:
            raise BadOutputError("it does not read its commands")
        self.flush()

    def flush(self) -> None:
        """Write what the pipe takes, and ask WeeChat to call again for the rest.

        Raises BrokenPipeError if the helper does not read any more.
        """
        try:
            while self._unsent:
                self._unsent = self._unsent[os.write(self._input.fileno(), self._unsent) :]
        except BlockingIOError:
            if not self._writing:
                self._writing = w.hook_fd(self._input.fileno(), 0, 1, 0, "on_helper_input", "")
            return
        if self._writing:
            w.unhook(self._writing)
            self._writing = ""

    def read(self) -> list[bytes] | None:
        """Return the lines that have arrived, or None if the helper has ended."""
        data = os.read(self._output.fileno(), _READ)
        if not data:
            return None
        lines, self._pending = split_lines(self._pending, data)
        return lines

    def stop(self) -> list[bytes]:
        """Close its input, wait for the end, and return its last lines."""
        self._unhook()
        self._input.close()
        end = time.monotonic() + _STOP_SECONDS
        data = b""
        # It could wait for its output to be read.
        while len(data) < _MAX_UNSENT and (left := end - time.monotonic()) > 0:
            if not select.select([self._output], [], [], left)[0]:
                break
            piece = os.read(self._output.fileno(), _READ)
            if not piece:
                break
            data += piece
        self._output.close()
        try:
            self._process.wait(max(0.0, end - time.monotonic()))
        except subprocess.TimeoutExpired:
            self._kill()
        return split_lines(self._pending, data)[0]

    def abandon(self) -> None:
        """End it at once."""
        self._unhook()
        self._input.close()
        self._output.close()
        self._kill()

    def _kill(self) -> None:
        self._process.kill()
        self._process.wait()

    def _unhook(self) -> None:
        for hook in filter(None, [self._reading, self._writing]):
            w.unhook(hook)
        self._reading = self._writing = ""


# --- The script -------------------------------------------------------------------------------

_NAME: Final = "chut"
_SETTINGS: Final = {
    "helper": ("chut", "The program chut, or its path if WeeChat does not find it"),
    "state_dir": ("", "The directory with your identity, if it is not the usual one"),
    "burst": ("", "How many lines chut sends at once, 1 to 20"),
    "interval": ("", "After how many seconds it sends the next one, 1 to 10"),
    "server": ("", "Set by /chut peer"),
    "nick": ("", "Set by /chut peer"),
    "notify": ("", "What /chut peer added to the list of /notify"),
}
_NO_PEER: Final = "Say who your peer is: /chut peer <server> <nick>"
_RESTART: Final = "Type /chut restart to start it again"
_INSTEAD: Final = (
    "Write in the chut buffer instead, or type /chut guard off to send without encryption"
)
# How often the same trouble is reported, and how long a 401 can be the answer to a frame.
_MINUTE: Final = 60.0

# Marks stand in the left column, which text cannot reach. WeeChat makes that column as wide as its
# longest entry, so they are short, and reasons stand elsewhere (WEE-11).
_WAITING: Final = "waiting"
_REFUSED: Final = "not sent"
_LOST: Final = "not sent?"
_LATE: Final = "late"
_FURTHER_LINE: Final = "│"


def _as_text(value: str | bytes) -> str:
    """WeeChat passes bytes if a line is not UTF-8."""
    return value.decode(errors="replace") if isinstance(value, bytes) else value


def _parse(line: str) -> dict[str, str]:
    return w.info_get_hashtable("irc_message_parse", {"message": line})


def _symbol(name: str) -> str:
    """Return WeeChat's symbol for a kind of line. It comes with the tab that ends the column."""
    return w.prefix(name).removesuffix("\t") + w.color("reset")


def _marked(prefix: str, mark: str) -> str:
    return f"{prefix} ({mark})" if mark else prefix


def _tag(number: int) -> str:
    return f"chut_id_{number}"


def _find_line(buffer: str, tag: str) -> str:
    """Return the data of the newest line whose first tag is this one, or an empty pointer."""
    lines = w.hdata_pointer(w.hdata_get("buffer"), buffer, "own_lines")
    line = w.hdata_pointer(w.hdata_get("lines"), lines, "last_line")
    while line:
        data = w.hdata_pointer(w.hdata_get("line"), line, "data")
        if w.hdata_string(w.hdata_get("line_data"), data, "0|tags_array") == tag:
            return data
        line = w.hdata_pointer(w.hdata_get("line"), line, "prev_line")
    return ""


def _has_row(infolist: str, matches: Callable[[str], bool]) -> bool:
    try:
        while w.infolist_next(infolist):
            if matches(infolist):
                return True
        return False
    finally:
        w.infolist_free(infolist)


class Script:
    """Everything that changes while the script runs."""

    def __init__(self) -> None:
        """Begin with nothing. Without WeeChat nothing can be loaded."""
        self.server = ""
        self.peer: Peer | None = None
        self.helper: Helper | None = None
        self._hooks: list[str] = []
        self._told: dict[str, object] = {}
        self._fingerprint = ""
        self._forget_helper()
        self._messages = Messages()
        # The left column of messages that can still change, without their marks.
        self._prefixes: dict[int, str] = {}
        self._recall = Recall()
        self._title = ""
        self._reported: dict[str, float] = {}
        self._last_line = -_MINUTE
        # Never saved, so that it is on again after the next start (WEE-17).
        self._guard = True
        self._sending: str | None = None

    def _forget_helper(self) -> None:
        # Whether it has answered, and what it said since its start.
        self._greeted = False
        self._role: str | None = None
        self._state = ""
        self._epoch: int | None = None

    # The buffer.

    def _buffer(self) -> str:
        if buffer := w.buffer_search("python", _NAME):
            return buffer
        self._title = self._describe()
        properties = {
            "title": self._title,
            "localvar_set_no_log": "1",
            # Otherwise text from a relay is cut into one message for each line.
            "input_multiline": "1",
        }
        return w.buffer_new_props(_NAME, properties, "on_input", "", "", "")

    def _describe(self) -> str:
        if self.peer is None:
            return "chut: no peer"
        away = " (offline)" if self.peer.away else ""
        parts = [f"chut: {self.peer.nick} on {self.server}{away}"]
        if self.helper is None:
            parts.append("helper stopped")
        elif self._state:
            parts.append(f"session: {STATES[self._state][1]}")
        if waiting := self._messages.summary(away=self.peer.away):
            parts.append(waiting)
        if not self._guard:
            parts.append("guard off")
        return safe(" | ".join(parts))

    def refresh_title(self) -> None:
        """Show what has changed, if the buffer is open."""
        title = self._describe()
        buffer = w.buffer_search("python", _NAME)
        if buffer and title != self._title:
            self._title = title
            w.buffer_set(buffer, "title", title)

    def show(self, text: str) -> None:
        """Show a line about the state of things."""
        self._print("network", "chut_status,notify_none", text)

    def show_error(self, text: str) -> None:
        """Show a line that the user should not miss."""
        self._print("error", "chut_error,notify_private", text)

    def _print(self, prefix: str, tags: str, text: str) -> None:
        w.prnt_date_tags(self._buffer(), 0, tags, f"{_symbol(prefix)}\t{safe(text)}")

    def _print_chat(self, nick: str, color: str, mark: str, tags: str, text: str) -> str:
        """Show chat, and return its left column without the mark."""
        name = f"{color}{safe(nick)}{w.color('reset')}"
        action = action_of(text)
        prefix = name if action is None else _symbol("action")
        first, *further = (
            w.hook_modifier_exec("irc_color_decode", "1", line)
            for line in chat_lines(text if action is None else action)
        )
        if action is not None:
            first = f"{name} {first}"
        buffer = self._buffer()
        # The tag keeps chat out of logs even if the user changes the buffer's variables (WEE-8).
        w.prnt_date_tags(buffer, 0, f"{tags},no_log", f"{_marked(prefix, mark)}\t{first}")
        for line in further:
            w.prnt_date_tags(buffer, 0, "notify_none,no_log", f"{_FURTHER_LINE}\t{line}")
        return prefix

    def _change_mark(self, number: int, mark: str) -> None:
        """Change the mark of one of the user's messages for the last time."""
        prefix = self._prefixes.pop(number)
        buffer = w.buffer_search("python", _NAME)
        if buffer and (line := _find_line(buffer, _tag(number))):
            w.hdata_update(w.hdata_get("line_data"), line, {"prefix": _marked(prefix, mark)})

    def complain(self, error: Exception) -> None:
        """Report a mistake in this script, without the message, which can contain chat."""
        line = traceback.extract_tb(error.__traceback__)[-1].lineno
        self.show_error(f"Internal error: {type(error).__name__} in line {line} of chut.py")

    def _seldom(self, trouble: str) -> bool:
        """Say whether this was not reported within the last minute, and note it."""
        now = time.monotonic()
        if now - self._reported.get(trouble, -_MINUTE) < _MINUTE:
            return False
        self._reported[trouble] = now
        return True

    # Loading and settings.

    def load(self) -> None:
        """Begin with the saved settings."""
        for name, (value, description) in _SETTINGS.items():
            if not w.config_is_set_plugin(name):
                w.config_set_plugin(name, value)
            w.config_set_desc_plugin(name, description)
        server, nick = w.config_get_plugin("server"), w.config_get_plugin("nick")
        if server and is_nick(nick):
            self._watch(server, nick)
            self.start_helper()
        self.refresh_title()

    def use_peer(self, server: str, nick: str) -> None:
        """Save who the peer is, and begin to watch them."""
        servers = w.infolist_get("irc_server", "", "")
        if not _has_row(servers, lambda row: w.infolist_string(row, "name") == server):
            raise UsageError(f"WeeChat has no server with the name {server}")
        added_server, _, added_nick = w.config_get_plugin("notify").partition(",")
        if added_nick:
            w.command("", f"/notify del {added_nick} {added_server}")
        w.config_set_plugin("notify", "")
        if self._listed(server, nick) is None:
            w.command("", f"/notify add {nick} {server}")
            w.config_set_plugin("notify", f"{server},{nick}")
        w.config_set_plugin("server", server)
        w.config_set_plugin("nick", nick)
        self._watch(server, nick)
        if self.helper:
            self._tell_state()
        else:
            self.start_helper()

    @staticmethod
    def _listed(server: str, nick: str) -> int | None:
        """Return what /notify knows: 1 online, 0 offline, -1 unknown, None not in the list."""
        found: list[int] = []

        def matches(row: str) -> bool:
            if fold(w.infolist_string(row, "nick")) != fold(nick):
                return False
            found.append(w.infolist_integer(row, "is_on_server"))
            return True

        _has_row(w.infolist_get("irc_notify", "", server), matches)
        return found[0] if found else None

    def _watch(self, server: str, nick: str) -> None:
        for hook in self._hooks:
            w.unhook(hook)
        signals = {
            f"{server},irc_raw_in_privmsg": "on_privmsg",
            f"{server},irc_raw_in_nick": "on_nick",
            f"{server},irc_raw_in_quit": "on_quit",
            f"{server},irc_raw_in_401": "on_no_such_nick",
            "irc_server_connected": "on_connected",
            "irc_server_disconnected": "on_disconnected",
            "irc_notify_join": "on_online",
            "irc_notify_quit": "on_offline",
        }
        self._hooks = [w.hook_signal(name, function, "") for name, function in signals.items()]
        self.server = server
        self.peer = Peer.saved_as(nick)

        def connected(row: str) -> bool:
            is_it = w.infolist_string(row, "name") == server
            return is_it and bool(w.infolist_integer(row, "is_connected"))

        # WeeChat does not repeat old signals for a script that is loaded later.
        if _has_row(w.infolist_get("irc_server", "", ""), connected):
            self.peer = self.peer.server_connected()
            if self._listed(server, nick) == 0:
                self.peer = self.peer.went_offline()

    # The helper.

    def start_helper(self) -> None:
        """Start the helper, unless it runs."""
        if self.peer is None:
            raise UsageError(_NO_PEER)
        # The user needs a place to write, also before there is something to show.
        self._buffer()
        if self.helper:
            return
        program = str(Path(w.config_get_plugin("helper") or _NAME).expanduser())
        arguments = [program, "helper"]
        for name in ["state_dir", "burst", "interval"]:
            if value := w.config_get_plugin(name):
                value = str(Path(value).expanduser()) if name == "state_dir" else value
                arguments += [f"--{name.replace('_', '-')}", value]
        try:
            self.helper = Helper(arguments)
        except OSError as error:
            self.show_error(
                f"Cannot start {program}: {error.strerror}. If it is installed, enter its path"
                " with /set plugins.var.python.chut.helper, and then /chut restart"
            )
            return
        self._told = {}
        self.tell({"type": "hello", "v": 1})
        self._tell_state()
        self.tell({"type": "status"})

    def stop_helper(self) -> None:
        """Stop the helper cleanly, if it runs."""
        helper, self.helper = self.helper, None
        if helper:
            with contextlib.suppress(BadOutputError):
                self._handle_all(helper.stop())
            self._helper_is_gone()

    def _helper_is_gone(self) -> None:
        """Nobody can say any more what became of the open messages (WEE-4)."""
        self._forget_helper()
        count = self._messages.waiting
        for number in self._messages.open:
            self._change_mark(number, _LOST)
        self._messages = self._messages.lost()
        if count:
            self.show_error(
                f"{count} {'message was' if count == 1 else 'messages were'} possibly not sent."
                " Ask your peer before you send them again"
            )

    def tell(self, command: dict[str, object]) -> None:
        """Send a command to the helper, if it runs."""
        if self.helper:
            try:
                self.helper.send(command)
            except BadOutputError as error:
                self._give_up(str(error))
            except BrokenPipeError:
                self._has_ended()

    def flush_helper(self) -> None:
        """Write what the helper did not take before."""
        if self.helper:
            try:
                self.helper.flush()
            except BrokenPipeError:
                self._has_ended()

    def _tell_state(self) -> None:
        if self.peer is None:
            return
        state: dict[str, object] = {
            "type": "irc_state",
            "connected": self.peer.reachable,
            "target": self.peer.nick,
            # Unknown, so that no line is cut off if the server changes the user's host.
            "prefix_len": None,
        }
        if state != self._told:
            self._told = state
            self.tell(state)

    def _has_ended(self) -> None:
        """Go on without the helper. Only the user starts it again (ERR-3)."""
        # It may have written why.
        self.stop_helper()
        self.show_error(f"The helper has stopped. {_RESTART}")

    def _give_up(self, reason: str) -> None:
        """End a helper that does not do what it should."""
        helper, self.helper = self.helper, None
        if helper:
            helper.abandon()
            self._helper_is_gone()
            self.show_error(f"The helper has stopped: {reason}. {_RESTART}")

    def read_helper(self) -> None:
        """Handle what the helper has written."""
        if self.helper is None:
            return
        try:
            lines = self.helper.read()
            if lines is None:
                self._has_ended()
            else:
                self._handle_all(lines)
        except BadOutputError as error:
            self._give_up(str(error))

    def _handle_all(self, lines: list[bytes]) -> None:
        for line in lines:
            event = read_event(line)
            try:
                self._handle(event)
            except BadOutputError:
                raise
            except Exception as error:  # noqa: BLE001
                # One event that cannot be shown must not hide the next ones.
                self.complain(error)

    def _handle(self, event: dict[str, Any]) -> None:
        match event["type"]:
            case "hello":
                if event["v"] != 1:
                    raise BadOutputError("it is of another version than this script")
                self._fingerprint = event["fingerprint"]
                self._role = event.get("role")
                self._greeted = True
            case "send_line":
                self._send_line(event["text"])
            case "chat":
                self._show_chat(event["text"], late=event["late"])
            case "chat_status":
                self._update_message(event["id"], event["status"], event["reason"] or "")
            case "gap":
                self._show_gap(event["count"])
            case "session":
                self._show_state(event["state"], event["epoch"])
            case "updated":
                self._epoch = event["epoch"]
                self.show(f"The keys were replaced (epoch {self._epoch})")
            case "pinned":
                self._role = event["role"]
                self.show(
                    f"Pinned your peer's fingerprint {event['fingerprint']}. Next, both of you"
                    " type /chut start"
                )
            case "offer":
                since = age(event["created"], int(time.time()))
                self._print(
                    "network",
                    "chut_status,notify_private",
                    f"Your peer, with the fingerprint {event['fingerprint']}, has offered a new"
                    f" session {since} ago. Type /chut start to accept it",
                )
            case "error":
                self.show_error(event["message"])
            case "unknown":
                self.show_error("The helper reported something unknown to this script")

    def _show_chat(self, text: str, *, late: bool) -> None:
        nick = self.peer.nick if self.peer else ""
        color = w.info_get("nick_color", nick)
        self._print_chat(nick, color, _LATE if late else "", "chut_chat,notify_private", text)

    def _show_gap(self, count: int) -> None:
        self.show(
            "1 message from your peer is missing. It may still arrive"
            if count == 1
            else f"{count} messages from your peer are missing. They may still arrive"
        )

    def _show_state(self, state: str, epoch: int | None) -> None:
        if state != self._state:
            self.show(STATES[state][0])
        self._state, self._epoch = state, epoch

    def _update_message(self, number: int, status: str, reason: str) -> None:
        if status == "queued":
            self._messages = self._messages.queued(number, reason)
            return
        self._messages = self._messages.finished(number)
        if status == "sent":
            self._change_mark(number, "")
        else:
            self._change_mark(number, _REFUSED)
            self.show_error(f"Not sent: {reason}")

    # What the user enters.

    def enter(self, text: str) -> bool:
        """Send chat, and say whether the input line can be cleared (WEE-12)."""
        entered = read_input(text)
        if isinstance(entered, Chat):
            if not self._send_chat(entered.text):
                return False
            self._recall = self._recall.add(text)
        elif entered is not Entered.NOTHING:
            self.show_error("Not sent. To send text that starts with /, start it with //")
            return False
        return True

    def _send_chat(self, text: str) -> bool:
        if self.helper is None:
            self.show_error(f"Not sent: {self._why_no_helper()}")
            return False
        messages, number = self._messages.enter()
        command: dict[str, object] = {"type": "send_chat", "id": number, "text": text}
        if len(json.dumps(command)) > MAX_LINE:
            self.show_error("Not sent: it is much too long")
            return False
        nick = w.info_get("irc_nick", self.server) or "you"
        tags = f"{_tag(number)},chut_chat,self_msg,notify_none"
        prefix = self._print_chat(nick, w.color("chat_nick_self"), _WAITING, tags, text)
        # Only now, so that a message that cannot be shown is not sent either.
        self._messages = messages
        self._prefixes[number] = prefix
        self.tell(command)
        return True

    def _why_no_helper(self) -> str:
        return f"the helper does not run. {_RESTART if self.peer else _NO_PEER}"

    def remember(self, command: str) -> None:
        """Let the arrow keys bring back a command that WeeChat runs."""
        self._recall = self._recall.add(command)

    def recall(self, direction: str, current: str) -> str:
        """Return what an arrow key brings into the input line."""
        step = self._recall.older if direction == "older" else self._recall.newer
        self._recall, text = step(current)
        return text

    # IRC.

    def _send_line(self, text: str) -> None:
        if self.helper is None or self.peer is None:
            return
        if not is_sendable(text):
            self.show_error("The helper wanted to send what is not a line of chut. It was not sent")
            return
        buffer = w.info_get("irc_buffer", self.server)
        if not buffer:
            self.show_error(f"The server {self.server} has no buffer. A line was not sent")
            return
        self._last_line = time.monotonic()
        self._sending = f"PRIVMSG {self.peer.nick} :{text}"
        try:
            w.command(buffer, f"/quote {self._sending}")
        finally:
            self._sending = None

    # The guard.

    @property
    def guarded(self) -> frozenset[str]:
        """The names to which nothing but frames may go."""
        return self.peer.guarded if self.peer and self._guard else frozenset()

    def stops_command(self, buffer: str, command: str) -> bool:
        """Say whether a command writes to the peer. WeeChat would show it, although not sent."""
        if not self.guarded or self._sending:
            return False
        server = w.buffer_get_string(buffer, "localvar_server")
        here = w.buffer_get_string(buffer, "localvar_channel")
        server, targets = command_targets(command, server, here)
        # Outside the buffers of IRC there is no server, and WeeChat could choose any.
        return server in {"", self.server} and not self.guarded.isdisjoint(targets)

    def stops_text(self, buffer: str) -> bool:
        """Say whether the input line would write to the peer. WeeChat handles each line alone."""
        if not self.guarded:
            return False
        in_query = (
            w.buffer_get_string(buffer, "localvar_server") == self.server
            and fold(w.buffer_get_string(buffer, "localvar_channel")) in self.guarded
        )
        return any(
            self.stops_command(buffer, line) if _COMMAND.fullmatch(line) else in_query
            for line in w.buffer_get_string(buffer, "input").split("\n")
            if line
        )

    @staticmethod
    def hint(buffer: str) -> None:
        """Say where the user tried to write that nothing was sent."""
        text = f"Not sent: this would not be encrypted. {_INSTEAD}"
        w.prnt_date_tags(buffer, 0, "chut_error,notify_none", f"{_symbol('error')}\t{text}")

    def stops_line(self, server: str, line: str) -> bool:
        """Decide directly before the server, and report what is stopped (WEE-15)."""
        if server != self.server or not must_stop(line, self.guarded, self._sending):
            return False
        # The peer can ask for any number of automatic replies.
        is_reply = "NOTICE" in line.upper() and ":\x01" in line
        if not is_reply or self._seldom("automatic reply"):
            self.show_error(f"A message to your peer was stopped: it was not encrypted. {_INSTEAD}")
        return True

    def switch_guard(self, *, on: bool) -> None:
        """Turn the guard on, or off until the script is loaded again."""
        self._guard = on
        self.show(
            "The guard is on"
            if on
            else "The guard is off. What you write to your peer outside of the chut buffer is not"
            " encrypted. Type /chut guard on to turn it on again"
        )

    # Frames of the peer.

    def receive(self, line: str) -> bool:
        """Take a private message that contains a frame. Returns whether to hide it."""
        if self.peer is None:
            return False
        message = _parse(line)
        sender, target, text = message["nick"], message["channel"], message["text"]
        if not is_frame(text):
            return False
        own = fold(w.info_get("irc_nick", self.server))
        if fold(sender) == own and fold(target) in self.peer.guarded:
            return True  # Sent back by a server with echo-message.
        if not self.peer.is_peer(sender) or fold(target) != own:
            return False
        self.update_peer(self.peer.heard_from())
        if self.helper:
            self.tell({"type": "irc_line", "text": text})
        elif self._seldom("no helper"):
            self.show_error(
                "Encrypted messages arrive and are being lost, because the helper does not run."
                f" {_RESTART}"
            )
        return True

    def update_peer(self, peer: Peer) -> None:
        """Take over what is new about the peer, and tell the user and the helper."""
        old, self.peer = self.peer, peer
        if old is None:
            return
        if peer.nick != old.nick:
            self.show(f"Your peer is now {peer.nick}")
        if peer.away and not old.away:
            self.show("Your peer is offline. Messages wait until they are back")
        elif old.away and peer.reachable:
            self.show("Your peer is online again")
        self._tell_state()

    def renamed(self, old: str, new: str) -> None:
        """Follow the peer, if it is them and the name is possible."""
        if self.peer is None or not self.peer.is_peer(old):
            return
        peer = self.peer.renamed(old, new)
        if not peer.is_peer(new):
            self.show_error(
                f"Your peer is now {new}. chut does not follow this, and uses {peer.nick}"
            )
        self.update_peer(peer)

    def no_such_nick(self, nick: str) -> None:
        """Report that frames did not arrive, if the server's answer can be about them."""
        if self.peer is None or not self.peer.is_peer(nick):
            return
        if time.monotonic() - self._last_line < _MINUTE and self._seldom("no such nick"):
            self.show_error(f"The server knows no {nick}. What was sent just now is lost")
        self.update_peer(self.peer.is_gone(nick))

    # Commands.

    def run(self, request: Request) -> None:
        """Do what the user asks for with /chut."""
        match request.name:
            case "status":
                self._show_status()
            case "peer":
                self.use_peer(*request.values)
            case "restart":
                self.stop_helper()
                self.start_helper()
            case "pin":
                self._check_pin()
                self._ask({"type": "pin", "fingerprint": request.values[0]})
            case "replace":
                self._ask({"type": "pin", "fingerprint": request.values[0]})
            case "start" | "rekey":
                self._ask({"type": request.name})
            case "guard on" | "guard off":
                self.switch_guard(on=request.name == "guard on")

    def _ask(self, command: dict[str, object]) -> None:
        if self.helper is None:
            raise UsageError(f"Not done: {self._why_no_helper()}")
        self.tell(command)

    def _check_pin(self) -> None:
        """Refuse a pin that would delete a session, or could do so (WEE-13)."""
        if self.helper and not self._greeted:
            raise UsageError("Not done: the helper has not answered yet. Try again")
        if self._role:
            raise UsageError(
                "Not done: a peer is already pinned. Another fingerprint deletes the session. If"
                " you want that, use /chut pin -replace <fingerprint>"
            )

    def _show_status(self) -> None:
        w.buffer_set(self._buffer(), "display", "1")
        if self.peer is None:
            self.show(_NO_PEER)
            return
        self.show(f"Your fingerprint: {self._fingerprint or 'unknown until the helper runs'}")
        saved = f", saved as {self.peer.saved}" if self.peer.following else ""
        away = ", offline" if self.peer.away else ""
        self.show(f"Peer: {self.peer.nick} on {self.server}{saved}{away}")
        self.show(f"Guard: {'on' if self._guard else 'off. Type /chut guard on'}")
        self.show(f"Helper: {'running' if self.helper else f'stopped. {_RESTART}'}")
        if not self._greeted:
            return
        pinned = f"yes, you are side {self._role}" if self._role else "no. Use /chut pin"
        self.show(f"Fingerprint of your peer pinned: {pinned}")
        epoch = "" if self._epoch is None else f", epoch {self._epoch}"
        self.show(f"Session: {STATES[self._state][1] if self._state else 'unknown'}{epoch}")
        self.show(f"Waiting messages: {self._messages.waiting}")

    def before_upgrade(self) -> None:
        """Leave nothing that WeeChat would write to its file (WEE-8)."""
        self.stop_helper()
        if buffer := w.buffer_search("python", _NAME):
            w.buffer_close(buffer)
        # If WeeChat was only told to save, this script goes on.
        w.hook_timer(1000, 0, 1, "on_still_here", "")


_script = Script()


# --- What WeeChat calls -----------------------------------------------------------------------


def _can_be_frame(*arguments: object) -> bool:
    line = arguments[-1]
    return (b":chut" in line) if isinstance(line, bytes) else (":chut" in str(line))


def _is_our_buffer(_data: object, buffer: object, *_rest: object) -> bool:
    return buffer == w.buffer_search("python", _NAME)


def _is_guarding(*_arguments: object) -> bool:
    return bool(_script.guarded)


def _never(*_arguments: object) -> bool:
    return False


def callback[**P](
    *, eat_if: Callable[..., bool] = _never
) -> Callable[[Callable[P, int]], Callable[P, int]]:
    """Catch every error. WeeChat would write its message to a log, and that can contain chat.

    After an error, WeeChat goes on with its own handling, unless `eat_if` says for the arguments
    that this would show a frame, chat in a history, or stopped text as if it was sent.
    """

    def decorate(function: Callable[P, int]) -> Callable[P, int]:
        @functools.wraps(function)
        def call(*args: P.args, **kwargs: P.kwargs) -> int:
            try:
                result = function(*args, **kwargs)
                _script.refresh_title()
                return result
            except Exception as error:  # noqa: BLE001
                with contextlib.suppress(Exception):
                    _script.complain(error)
                return w.WEECHAT_RC_OK_EAT if eat_if(*args) else w.WEECHAT_RC_OK

        return call

    return decorate


@callback()
def on_command(_data: str, _buffer: str, arguments: str) -> int:
    """Run /chut."""
    try:
        _script.run(read_command(arguments))
    except UsageError as error:
        _script.show_error(str(error))
    return w.WEECHAT_RC_OK


@callback()
def on_input(_data: str, _buffer: str, text: str | bytes) -> int:
    """Take text that a relay or another script gives to the chut buffer."""
    _script.enter(_as_text(text))
    return w.WEECHAT_RC_OK


@callback(eat_if=_is_our_buffer)
def on_enter(data: str, buffer: str, _command: str) -> int:
    """Take the input line of the chut buffer, before WeeChat puts it in its history.

    In other buffers, stop what would write to the peer, for the same reason.
    """
    text = w.buffer_get_string(buffer, "input")
    is_chat = _is_our_buffer(data, buffer) and read_input(text) is not Entered.COMMAND
    if not is_chat and _script.stops_text(buffer):
        _script.hint(buffer)
        return w.WEECHAT_RC_OK_EAT
    if not _is_our_buffer(data, buffer):
        return w.WEECHAT_RC_OK
    if not is_chat:
        _script.remember(text)
        return w.WEECHAT_RC_OK
    if _script.enter(text):
        w.buffer_set(buffer, "input", "")
    return w.WEECHAT_RC_OK_EAT


@callback(eat_if=_is_guarding)
def on_writing_command(_data: str, buffer: str, command: str) -> int:
    """Stop a command that writes to the peer, also from an alias or another script."""
    if _script.stops_command(buffer, command):
        _script.hint(buffer)
        return w.WEECHAT_RC_OK_EAT
    return w.WEECHAT_RC_OK


def on_outgoing(_data: str, _modifier: str, server: str, line: str | bytes) -> str | bytes:
    """Return the line that goes to the server, or nothing to stop it.

    WeeChat would send the line if this failed. So everything is inside `try`.
    """
    try:
        return "" if _script.stops_line(server, _as_text(line)) else line
    except Exception as error:  # noqa: BLE001
        with contextlib.suppress(Exception):
            _script.complain(error)
        return ""


@callback()
def on_arrow(direction: str, buffer: str, _command: str) -> int:
    """Go through the script's own history in the chut buffer."""
    if not _is_our_buffer(direction, buffer):
        return w.WEECHAT_RC_OK
    text = _script.recall(direction, w.buffer_get_string(buffer, "input"))
    w.buffer_set(buffer, "input", text)
    w.buffer_set(buffer, "input_pos", str(len(text)))
    return w.WEECHAT_RC_OK_EAT


@callback()
def on_helper_output(_data: str, _fd: int) -> int:
    """Read the helper's output."""
    _script.read_helper()
    return w.WEECHAT_RC_OK


@callback()
def on_helper_input(_data: str, _fd: int) -> int:
    """Write what the helper did not take before."""
    _script.flush_helper()
    return w.WEECHAT_RC_OK


@callback(eat_if=_can_be_frame)
def on_privmsg(_data: str, _signal: str, line: str | bytes) -> int:
    """Take the frames of the peer, and leave everything else to WeeChat."""
    if _can_be_frame(line) and _script.receive(_as_text(line)):
        return w.WEECHAT_RC_OK_EAT
    return w.WEECHAT_RC_OK


@callback()
def on_nick(_data: str, _signal: str, line: str | bytes) -> int:
    """Follow the peer to a new nick."""
    message = _parse(_as_text(line))
    _script.renamed(message["nick"], message["arguments"].removeprefix(":"))
    return w.WEECHAT_RC_OK


@callback()
def on_quit(_data: str, _signal: str, line: str | bytes) -> int:
    """Stop following a nick that quits."""
    if _script.peer:
        _script.update_peer(_script.peer.is_gone(_parse(_as_text(line))["nick"]))
    return w.WEECHAT_RC_OK


@callback()
def on_no_such_nick(_data: str, _signal: str, line: str | bytes) -> int:
    """Read the answer to a message to someone who is not there."""
    _script.no_such_nick(_parse(_as_text(line))["arguments"].split(" ")[1])
    return w.WEECHAT_RC_OK


@callback()
def on_connected(_data: str, _signal: str, server: str) -> int:
    """Go on when the server is connected."""
    if _script.peer and server == _script.server:
        _script.update_peer(_script.peer.server_connected())
    return w.WEECHAT_RC_OK


@callback()
def on_disconnected(_data: str, _signal: str, server: str) -> int:
    """Wait when the server is not connected."""
    if _script.peer and server == _script.server:
        _script.update_peer(_script.peer.server_disconnected())
    return w.WEECHAT_RC_OK


def _is_saved(server_and_nick: str) -> bool:
    server, _, nick = server_and_nick.rpartition(",")
    peer = _script.peer
    return peer is not None and server == _script.server and fold(nick) == fold(peer.saved)


@callback()
def on_online(_data: str, _signal: str, server_and_nick: str) -> int:
    """Go on when WeeChat reports the peer."""
    if _script.peer and _is_saved(server_and_nick):
        _script.update_peer(_script.peer.came_online())
    return w.WEECHAT_RC_OK


@callback()
def on_offline(_data: str, _signal: str, server_and_nick: str) -> int:
    """Wait when WeeChat reports that the peer is gone."""
    if _script.peer and _is_saved(server_and_nick):
        _script.update_peer(_script.peer.went_offline())
    return w.WEECHAT_RC_OK


@callback()
def on_upgrade(_data: str, _signal: str, _nothing: str) -> int:
    """Prepare for /upgrade."""
    _script.before_upgrade()
    return w.WEECHAT_RC_OK


@callback()
def on_still_here(_data: str, _calls: int) -> int:
    """Go on after /upgrade -save, which ends nothing."""
    if _script.peer:
        _script.start_helper()
    return w.WEECHAT_RC_OK


@callback()
def on_unload() -> int:
    """Stop the helper with the script."""
    _script.stop_helper()
    return w.WEECHAT_RC_OK


def _main() -> None:
    w.hook_command(
        _NAME,
        "End-to-end encrypted chat with one peer",
        "peer <server> <nick> || pin [-replace] <fingerprint> || start || rekey || restart"
        " || guard on|off",
        "       : without arguments, shows the status\n"
        "   peer: sets who your peer is\n"
        "    pin: trusts the peer with this fingerprint, and no other\n"
        "  start: starts a new session. Your peer has to do it as well\n"
        "  rekey: replaces the keys of the session now. This also happens every day\n"
        "restart: starts the helper again\n"
        "  guard: stops what is not encrypted on its way to your peer. On after each start\n\n"
        "In the chut buffer, /me sends an action, and // at the start sends text that starts"
        " with /.",
        "peer %(irc_servers) %(nicks) || pin -replace || start || rekey || restart || guard on|off",
        "on_command",
        "",
    )
    for name in _MESSAGES:
        w.hook_modifier(f"irc_out1_{name.lower()}", "on_outgoing", "")
    for name in _WRITING:
        w.hook_command_run(f"/{name} *", "on_writing_command", "")
    for action in ["return", "split_return"]:
        w.hook_command_run(f"/input {action}", "on_enter", "")
    w.hook_command_run("/input history_previous", "on_arrow", "older")
    w.hook_command_run("/input history_next", "on_arrow", "newer")
    w.hook_signal("upgrade", "on_upgrade", "")
    _script.load()


if __name__ == "__main__" and w.register(
    _NAME, "chut", "0.1", "", "End-to-end encrypted 1:1 chat", "on_unload", ""
):
    _main()
