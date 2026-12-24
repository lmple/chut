"""Two WeeChats with real helpers and throwaway keys talk to each other."""

import os
import random
import re
import signal
import time
from collections import Counter
from collections.abc import Iterator
from pathlib import Path

import pytest
from irc_server import IrcServer
from waiting import wait_until
from weechat_driver import WeeChat

SERVER = "irc.server.t"
# A session takes about 60 lines, and the helper never sends faster than one per second.
LONG = 60.0
# This word is in everything that the users enter. Only the two buffers may show it.
WORD = "Zurbagan"


@pytest.fixture
def irc() -> Iterator[IrcServer]:
    """Serve only the two users."""
    with IrcServer() as server:
        yield server


@pytest.fixture
def pair(tmp_path: Path, irc: IrcServer) -> Iterator[tuple[WeeChat, WeeChat]]:
    """Two users who are each other's peer, before they pin."""
    with (
        WeeChat(tmp_path / "alice", irc, nick="alice") as alice,
        WeeChat(tmp_path / "bob", irc, nick="bob") as bob,
    ):
        for weechat, peer in [(alice, "bob"), (bob, "alice")]:
            weechat.chut("init")
            weechat.command("/set plugins.var.python.chut.burst 20")
            weechat.command("/set plugins.var.python.chut.interval 1")
            weechat.command("/logger set 9")
            weechat.command("/join #chan", SERVER)
            weechat.command(f"/chut peer t {peer}")
            weechat.wait_for("There is no session")
        yield alice, bob


@pytest.fixture
def talking(pair: tuple[WeeChat, WeeChat]) -> tuple[WeeChat, WeeChat]:
    """Two users with a session."""
    pin(*pair)
    for weechat in pair:
        weechat.command("/chut start")
    for weechat in pair:
        weechat.wait_for("The session is active", limit=LONG)
    return pair


def fingerprint(weechat: WeeChat) -> str:
    """Read it like a user."""
    weechat.command("/chut")
    (*_, line) = [line["message"] for line in weechat.lines() if "Your fing" in line["message"]]
    (digits,) = re.findall("[0-9a-f]{64}", line)
    return str(digits)


def pin(alice: WeeChat, bob: WeeChat) -> None:
    """Let both pin each other."""
    prints = fingerprint(alice), fingerprint(bob)
    alice.command(f"/chut pin {prints[1]}")
    bob.command(f"/chut pin {prints[0]}")
    alice.wait_for("Pinned your peer")
    bob.wait_for("Pinned your peer")


def prefixes(weechat: WeeChat, text: str) -> list[str]:
    """Return the left column of the lines with exactly this text."""
    return [line["prefix"] for line in weechat.lines() if line["message"] == text]


def tell(sender: WeeChat, receiver: WeeChat, text: str) -> None:
    """Send a message, and wait until both sides show that it has arrived."""
    assert sender.type(text) == ""
    wait_until(lambda: prefixes(sender, text) == [sender.nick], f"{text!r} sent", LONG)
    wait_until(lambda: prefixes(receiver, text), f"{text!r} received", LONG)


def finish(irc: IrcServer, *weechats: WeeChat) -> None:
    """Quit, and look for plaintext at the server and in all files, also those of the helper."""
    for weechat in weechats:
        assert weechat.shown(WORD), "nothing was said"
        weechat.quit()
        assert not weechat.files_with(WORD)
    assert not [line for _, line in irc.received if WORD in line]
    messages = irc.messages()
    assert messages
    assert not [line for line in messages if not re.fullmatch("PRIVMSG [^ ]+ :chut1:.+", line)]


def test_session_and_chat(pair: tuple[WeeChat, WeeChat], irc: IrcServer) -> None:
    """From the first command to the first words, as the README describes it."""
    alice, bob = pair
    pin(alice, bob)
    for weechat in pair:
        weechat.command("/chut")
        weechat.wait_for("you are side")
    # Side B offers, and side A answers.
    a, b = (alice, bob) if alice.shown("you are side A") else (bob, alice)
    assert b.shown("you are side B")
    b.command("/chut start")
    a.wait_for("has offered a new session less than a minute ago", limit=LONG)
    assert a.shown(fingerprint(b))
    assert not a.shown("The session is active")
    a.command("/chut start")
    for weechat in pair:
        weechat.wait_for("The session is active", limit=LONG)
    tell(alice, bob, f"{WORD} one")
    tell(bob, alice, f"{WORD} two é " + chr(0x1F600))
    assert prefixes(bob, f"{WORD} one") == ["alice"]
    alice.type(f"/me says {WORD}")
    bob.wait_for(f"alice says {WORD}")
    assert prefixes(bob, f"alice says {WORD}") == prefixes(alice, f"alice says {WORD}") == [" *"]
    bob.type(f"\x02{WORD}\x02 first\nalice\t{WORD} second")
    alice.wait_for(f"{WORD} second")
    assert prefixes(alice, f"alice    {WORD} second") == ["│"]
    raw = [
        [line["raw"] for line in weechat.lines() if line["message"] == f"{WORD} first"]
        for weechat in pair
    ]
    assert raw[0] == raw[1] != [f"{WORD} first"]
    alice.type(WORD * 512)
    bob.wait_for(WORD * 512, limit=LONG)
    alice.type(WORD * 513)
    alice.wait_for("Not sent: it must have 1 to 4096 bytes")
    assert alice.type(f"/msg bob {WORD}", SERVER) == f"/msg bob {WORD}"
    alice.command("/input delete_line", SERVER)
    alice.command("/query bob", SERVER)
    assert alice.type(WORD, "irc.t.bob") == WORD
    alice.command("/input delete_line", "irc.t.bob")
    alice.command(WORD, "irc.t.bob")
    assert alice.shown("was stopped") == 1
    finish(irc, alice, bob)


def test_keys_are_replaced(talking: tuple[WeeChat, WeeChat], irc: IrcServer) -> None:
    """Chat entered meanwhile waits, and nothing is lost."""
    alice, bob = talking
    tell(alice, bob, f"{WORD} before")
    alice.command("/chut rekey")
    alice.wait_for("The keys are being replaced")
    alice.type(f"{WORD} meanwhile")
    for weechat in talking:
        weechat.wait_for("The keys were replaced (epoch 2)", limit=LONG)
    bob.wait_for(f"{WORD} meanwhile", limit=LONG)
    bob.command("/chut rekey")
    for weechat in talking:
        weechat.wait_for("The keys were replaced (epoch 3)", limit=LONG)
    tell(bob, alice, f"{WORD} after")
    alice.command("/chut")
    alice.wait_for("Session: active, epoch 3")
    finish(irc, alice, bob)


def test_new_nick_and_absence(talking: tuple[WeeChat, WeeChat], irc: IrcServer) -> None:
    """The session goes on, whatever the peer is called."""
    alice, bob = talking
    bob.command("/nick bobby", SERVER)
    alice.wait_for("Your peer is now bobby")
    bob.nick = "bobby"
    tell(alice, bob, f"{WORD} to the new name")
    tell(bob, alice, f"{WORD} from the new name")
    assert prefixes(alice, f"{WORD} from the new name") == ["bobby"]
    bob.command("/disconnect t")
    alice.wait_for("Your peer is offline")
    sent = len(irc.messages())
    alice.type(f"{WORD} while away")
    wait_until(lambda: "1 waiting: your peer is offline" in alice.get("title"), "the reason")
    time.sleep(1.5)
    assert len(irc.messages()) == sent
    assert prefixes(alice, f"{WORD} while away") == ["alice (waiting)"]
    bob.nick = "bob"
    bob.command("/connect t")
    bob.wait_for(f"{WORD} while away", limit=LONG)
    wait_until(lambda: prefixes(alice, f"{WORD} while away") == ["alice"], "the mark to go")
    finish(irc, alice, bob)


def test_restart_and_upgrade(talking: tuple[WeeChat, WeeChat], irc: IrcServer) -> None:
    """The session is still there, and the chat is not."""
    alice, bob = talking
    tell(alice, bob, f"{WORD} before")
    alice.quit()
    assert not alice.files_with(WORD)
    alice.start()
    alice.wait_for("The session is active")
    assert not alice.shown(WORD)
    assert not alice.shown("not stopped")
    bob.wait_for("Your peer is online again")
    tell(alice, bob, f"{WORD} after the restart")
    bob.upgrade()
    bob.wait_for("The session is active")
    assert not bob.shown(WORD)
    assert not bob.shown("not stopped")
    tell(alice, bob, f"{WORD} after the upgrade")
    tell(bob, alice, f"{WORD} back")
    finish(irc, alice, bob)


class Faults:
    """A server that loses, repeats, delays, replays and forges frames."""

    def __init__(self, seed: int) -> None:
        """Choose the faults."""
        self.source = random.Random(seed)
        self.on = True
        self.lost = 0
        self._seen: list[str] = []
        self._held: dict[str, str] = {}

    def __call__(self, sender: str, text: str) -> list[str]:
        """Return what arrives instead of a frame."""
        held = self._held.pop(sender, None)
        after = [held] if held else []
        self._seen.append(text)
        if not self.on:
            return [text, *after]
        match self.source.choices(
            ["pass", "lose", "repeat", "hold", "replay", "forge", "garbage"],
            [70, 8, 6, 6, 4, 4, 2],
        ):
            case ["lose"]:
                self.lost += 1
                return after
            case ["repeat"]:
                return [text, text, *after]
            case ["hold"] if not held:
                self._held[sender] = text
                return []
            case ["replay"]:
                return [self.source.choice(self._seen), text, *after]
            case ["forge"]:
                place = self.source.randrange(len(text) - 20, len(text))
                other = "A" if text[place] != "A" else "B"
                return [text[:place] + other + text[place + 1 :], text, *after]
            case ["garbage"]:
                return ["chut1:" + "x" * 30, "chut9:a", text, *after]
        return [text, *after]


def missing(weechat: WeeChat) -> int:
    """Add up what the user is told: the gaps, less what came late."""
    count = 0
    for line in weechat.lines():
        if found := re.match(r"(\d+) messages? from your peer (is|are) missing", line["message"]):
            count += int(found[1])
        if line["prefix"].endswith(" (late)"):
            count -= 1
    return count


def kill_helper(weechat: WeeChat) -> None:
    """Kill it as the system could, and start it again."""
    before = weechat.shown("The helper has stopped")
    (process,) = weechat.children()
    os.kill(process, signal.SIGKILL)
    wait_until(lambda: weechat.shown("The helper has stopped") > before, "the end of the helper")
    weechat.command("/chut restart")


@pytest.mark.parametrize("seed", [1, 2, 3])
def test_faults_during_chat(talking: tuple[WeeChat, WeeChat], irc: IrcServer, seed: int) -> None:
    """Whatever is shown was sent, once, and what is missing is reported."""
    faults = Faults(seed)
    irc.change = faults
    for number in range(60):
        for weechat in talking:
            weechat.type(f"{WORD} {weechat.nick} {number}")
        time.sleep(faults.source.uniform(0, 0.5))
        if number in {20, 40}:
            kill_helper(talking[number // 20 - 1])
    for weechat in talking:
        wait_until(lambda w=weechat: "waiting" not in w.get("title"), "an empty queue", 200)  # type: ignore[misc]
    faults.on = False
    for sender, receiver in [talking, talking[::-1]]:
        tell(sender, receiver, f"{WORD} {sender.nick} 60")
    assert faults.lost
    for sender, receiver in [talking, talking[::-1]]:
        check(sender, receiver)
    finish(irc, *talking)


def check(sender: WeeChat, receiver: WeeChat) -> None:
    """Compare what one side has sent with what the other one shows."""
    start = f"{WORD} {sender.nick} "
    marks = {
        line["message"]: line["prefix"]
        for line in sender.lines()
        if line["message"].startswith(start)
    }
    assert len(marks) == 61
    received = Counter(
        line["message"]
        for line in receiver.lines()
        if line["message"].startswith(start) and line["prefix"].startswith(sender.nick)
    )
    assert set(received.values()) == {1}
    refused = [text for text, prefix in marks.items() if prefix.endswith("(not sent)")]
    unknown = [text for text, prefix in marks.items() if prefix.endswith("(not sent?)")]
    assert not set(refused) & set(received)
    total = len(received) + missing(receiver)
    certain = len(marks) - len(refused) - len(unknown)
    print(sender.nick, len(received), missing(receiver), certain, len(unknown), len(refused))
    assert certain <= total <= certain + len(unknown)
