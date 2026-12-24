"""The chut buffer: entering and showing chat, and the commands (WEE-9 to WEE-14)."""

import time
from pathlib import Path

import pytest
from fake_helper import FakeHelper
from irc_server import IrcServer
from waiting import wait_until
from weechat_driver import CHUT, ROOT, WeeChat

ENDED = "The helper has stopped"
MINE = "ab" * 32
THEIRS = "cd" * 32


def find(weechat: WeeChat, text: str) -> dict[str, str]:
    """Return the only line with exactly this text."""
    (line,) = [line for line in weechat.lines() if line["message"] == text]
    return line


def wait_for_prefix(weechat: WeeChat, text: str, prefix: str) -> None:
    """Wait until the line with this text has this prefix."""
    wait_until(lambda: find(weechat, text)["prefix"] == prefix, f"{prefix!r} at {text!r}")


def receive(helper: FakeHelper, text: str, *, seq: int = 1, late: bool = False) -> None:
    """Let the helper report chat of the peer."""
    helper.emit("chat", seq=seq, text=text, late=late)


def test_message_is_sent(weechat: WeeChat, helper: FakeHelper, server: IrcServer) -> None:
    """One line, whose mark disappears, and nothing for IRC."""
    weechat.use(helper)
    assert weechat.type("good morning") == ""
    helper.wait_for_command(type="send_chat", id=1, text="good morning")
    assert find(weechat, "good morning")["prefix"] == "me (waiting)"
    helper.emit("chat_status", id=1, status="sent", reason=None)
    wait_for_prefix(weechat, "good morning", "me")
    assert server.messages() == []


def test_message_waits(weechat: WeeChat, helper: FakeHelper, server: IrcServer) -> None:
    """The title says why, and the script knows better if the peer is away."""
    weechat.use(helper)
    weechat.type("one")
    weechat.type("two")
    helper.emit("chat_status", id=1, status="queued", reason="IRC is not connected")
    wait_until(lambda: "2 waiting: IRC is not connected" in weechat.get("title"), "the reason")
    server.leave("peer")
    wait_until(lambda: "2 waiting: your peer is offline" in weechat.get("title"), "offline")
    assert "(offline)" in weechat.get("title")
    helper.emit("chat_status", id=1, status="sent", reason=None)
    helper.emit("chat_status", id=2, status="sent", reason=None)
    wait_until(lambda: "waiting" not in weechat.get("title"), "nothing waiting")
    wait_for_prefix(weechat, "two", "me")


def test_message_is_refused(weechat: WeeChat, helper: FakeHelper) -> None:
    """The mark stays, the reason follows, and the arrow key brings the text back."""
    weechat.use(helper)
    weechat.type("too much")
    helper.emit("chat_status", id=1, status="refused", reason="it is too long")
    wait_for_prefix(weechat, "too much", "me (not sent)")
    weechat.wait_for("Not sent: it is too long")
    messages = [line["message"] for line in weechat.lines()]
    assert messages.index("too much") < messages.index("Not sent: it is too long")
    weechat.command("/input history_previous", CHUT)
    assert weechat.get("input") == "too much"


def test_helper_ends_while_messages_wait(weechat: WeeChat, helper: FakeHelper) -> None:
    """Nobody knows whether they were sent, so nothing is sent again."""
    weechat.use(helper)
    for text in ["one", "two", "three"]:
        weechat.type(text)
    helper.wait_for_command(type="send_chat", id=3, text="three")
    helper.emit("chat_status", id=1, status="sent", reason=None)
    helper.emit("chat_status", id=2, status="queued", reason="IRC is not connected")
    helper.end()
    weechat.wait_for(ENDED)
    assert find(weechat, "one")["prefix"] == "me"
    assert find(weechat, "two")["prefix"] == "me (not sent?)"
    assert find(weechat, "three")["prefix"] == "me (not sent?)"
    assert weechat.shown("2 messages were possibly not sent") == 1
    assert "waiting" not in weechat.get("title")
    assert "helper stopped" in weechat.get("title")
    assert weechat.type("four") == "four"
    weechat.wait_for("Not sent: the helper does not run")
    helper.commands.clear()
    weechat.command("/chut restart")
    helper.hello(starts=2)
    weechat.type("four")
    helper.wait_for_command(type="send_chat", id=4, text="four")
    assert len(helper.sent("send_chat")) == 1


def test_text_in_other_ways(weechat: WeeChat, helper: FakeHelper) -> None:
    """A relay or another script gives text to the buffer without Enter."""
    weechat.use(helper)
    weechat.command("from elsewhere", CHUT)
    helper.wait_for_command(type="send_chat", id=1, text="from elsewhere")


@pytest.mark.parametrize("text", ["/usr/bin/env", "/ x", "/* x */", "/quit\nsecret"])
def test_unclear_text_stays(weechat: WeeChat, helper: FakeHelper, text: str) -> None:
    """Nothing is sent or run, and the hint says how to send it."""
    weechat.use(helper)
    assert weechat.type(text) == text
    weechat.wait_for("Not sent")
    assert weechat.shown("//")
    weechat.type("/" + text)
    helper.wait_for_command(type="send_chat", id=1, text=text)


def test_commands_go_to_weechat(weechat: WeeChat, helper: FakeHelper) -> None:
    """A mistyped one is an error there and not chat."""
    weechat.use(helper)
    assert weechat.type("/strat") == ""
    weechat.wait_for('Unknown command "strat"', "core.weechat")
    weechat.type("/chut start")
    helper.wait_for_command(type="start")
    assert weechat.type("") == ""
    assert not helper.sent("send_chat")


def test_much_too_long_text_stays(weechat: WeeChat, helper: FakeHelper) -> None:
    """The helper would not even read such a command, and so not answer."""
    weechat.use(helper)
    text = "é" * 20000
    assert weechat.type(text) == text
    weechat.wait_for("Not sent: it is much too long")
    weechat.type("short")
    helper.wait_for_command(type="send_chat", id=1, text="short")
    assert not weechat.shown("éé")


def test_arrow_keys_bring_back_commands(weechat: WeeChat, helper: FakeHelper) -> None:
    """As in every other buffer."""
    weechat.use(helper)
    weechat.type("/chut start")
    weechat.command("/input history_previous", CHUT)
    assert weechat.get("input") == "/chut start"


def test_text_with_several_lines(weechat: WeeChat, helper: FakeHelper) -> None:
    """One message, also from a relay."""
    weechat.use(helper)
    weechat.type("one\ntwo")
    weechat.command("three\nfour", CHUT)
    helper.wait_for_command(type="send_chat", id=1, text="one\ntwo")
    helper.wait_for_command(type="send_chat", id=2, text="three\nfour")


def test_arrow_keys(weechat: WeeChat, helper: FakeHelper) -> None:
    """Only in this buffer, and the cursor stands at the end."""
    weechat.use(helper)
    for text in ["one", "two é"]:
        weechat.type(text)
    weechat.command("/input insert draft", CHUT)
    seen = []
    for direction in ["previous", "previous", "previous", "next", "next", "next"]:
        weechat.command(f"/input history_{direction}", CHUT)
        seen.append(weechat.get("input"))
    assert seen == ["two é", "one", "one", "two é", "draft", "draft"]
    weechat.command("/input insert !", CHUT)
    assert weechat.get("input") == "draft!"
    weechat.type("/print a command", "irc.server.t")
    weechat.command("/input history_previous", "irc.server.t")
    assert weechat.get("input", "irc.server.t") == "/print a command"


def test_lines_of_a_message(weechat: WeeChat, helper: FakeHelper) -> None:
    """Only the script writes in the left column, so nothing can be forged."""
    weechat.use(helper)
    receive(helper, "first\nme\tforged\n\n--\tThe session is active")
    weechat.wait_for("The session is active")
    assert [(line["prefix"], line["message"]) for line in weechat.lines()[-4:]] == [
        ("peer", "first"),
        ("│", "me    forged"),
        ("│", ""),
        ("│", "--    The session is active"),
    ]


def test_dangerous_characters(weechat: WeeChat, helper: FakeHelper) -> None:
    """They are visible and have no effect."""
    weechat.use(helper)
    receive(helper, "a\x00b\x19F05c\x1b[31md\x1a\x01e" + chr(0x202E) + "f")
    weechat.wait_for("a<U+0000>b<U+0019>F05c<U+001B>[31md<U+001A><U+0001>e<U+202E>f")


def test_formatting(weechat: WeeChat, helper: FakeHelper) -> None:
    """Both sides see the same, and it ends with the line."""
    weechat.use(helper)
    text = "\x02bold\x02 \x0304red\nnext"
    weechat.type(text)
    helper.wait_for_command(type="send_chat", id=1, text=text)
    receive(helper, text)
    wait_until(lambda: weechat.shown("bold red") == 2, "both messages")
    bold = [line["raw"] for line in weechat.lines() if line["message"] == "bold red"]
    following = [line["raw"] for line in weechat.lines() if line["message"] == "next"]
    assert bold[0] == bold[1]
    assert bold[0].startswith("\x1a\x01bold\x1b\x01 \x19F")
    assert following == ["next", "next"]


def test_no_formatting_elsewhere(weechat: WeeChat, helper: FakeHelper) -> None:
    """Only chat can have colours."""
    weechat.use(helper)
    helper.emit("error", code="refused", message="\x0304red", fatal=False)
    weechat.wait_for("<U+0003>04red")


def test_actions(weechat: WeeChat, helper: FakeHelper, server: IrcServer) -> None:
    """The text starts with /me, and both sides show who does it."""
    weechat.use(helper)
    weechat.type("/me waves")
    helper.wait_for_command(type="send_chat", id=1, text="/me waves")
    assert find(weechat, "me waves")["prefix"] == " * (waiting)"
    helper.emit("chat_status", id=1, status="sent", reason=None)
    wait_for_prefix(weechat, "me waves", " *")
    receive(helper, "/me waves back")
    weechat.wait_for("peer waves back")
    assert find(weechat, "peer waves back")["prefix"] == " *"
    assert server.messages() == []


def test_late_and_missing(weechat: WeeChat, helper: FakeHelper) -> None:
    """As the helper reports them."""
    weechat.use(helper)
    helper.emit("gap", count=2)
    receive(helper, "third", seq=3)
    receive(helper, "first", seq=1, late=True)
    helper.emit("gap", count=1)
    weechat.wait_for("1 message from your peer is missing. It may still arrive")
    assert weechat.shown("2 messages from your peer are missing. They may still arrive") == 1
    assert find(weechat, "third")["prefix"] == "peer"
    assert find(weechat, "first")["prefix"] == "peer (late)"


def test_notifications(weechat: WeeChat, helper: FakeHelper) -> None:
    """Like in a query, but not for the user's own messages and the state of things."""
    weechat.use(helper)
    weechat.type("mine")
    receive(helper, "theirs\nmore")
    helper.emit("session", state="active", epoch=1, chat_paused=False)
    weechat.wait_for("The session is active")
    assert "notify_private" in find(weechat, "theirs")["tags"]
    assert "notify_none" in find(weechat, "mine")["tags"]
    (status,) = [line for line in weechat.lines() if "session is active" in line["message"]]
    assert "notify_none" in status["tags"]


def test_closed_buffer_opens_again(weechat: WeeChat, helper: FakeHelper) -> None:
    """Closing it stops nothing."""
    weechat.use(helper)
    weechat.type("before")
    weechat.command("/buffer close", CHUT)
    helper.emit("chat_status", id=1, status="sent", reason=None)
    receive(helper, "after")
    weechat.wait_for("after")
    assert not weechat.shown("before")
    assert not weechat.shown("Internal error")
    assert len(weechat.children()) == 1


def test_answer_for_an_unknown_message(weechat: WeeChat, helper: FakeHelper) -> None:
    """The helper is confused, and nothing it says about messages can be trusted."""
    weechat.use(helper)
    weechat.type("hello")
    helper.emit("chat_status", id=9, status="sent", reason=None)
    weechat.wait_for(ENDED)
    assert find(weechat, "hello")["prefix"] == "me (not sent?)"
    assert weechat.shown("1 message was possibly not sent") == 1


def test_restarted_helper_begins_anew(weechat: WeeChat, helper: FakeHelper) -> None:
    """What the last one said is not true any more."""
    weechat.use(helper)
    helper.emit("session", state="active", epoch=1, chat_paused=False)
    weechat.wait_for("The session is active")
    helper.commands.clear()
    weechat.command("/chut restart")
    helper.wait_for_command(type="status")
    assert "active" not in weechat.get("title")
    weechat.command(f"/chut pin {THEIRS}")
    weechat.wait_for("has not answered yet")
    helper.emit("session", state="active", epoch=1, chat_paused=False)
    wait_until(lambda: weechat.shown("The session is active") == 2, "the state again")


def test_title_after_loading(weechat: WeeChat, helper: FakeHelper) -> None:
    """The helper runs, although it has not answered yet."""
    weechat.use(helper)
    weechat.command("/python reload chut")
    title = weechat.get("title")
    assert "peer on t" in title
    assert "helper stopped" not in title


def test_strange_nick_and_reason(weechat: WeeChat, helper: FakeHelper, server: IrcServer) -> None:
    """The server and the helper choose them, and the title is text for WeeChat as well."""
    weechat.use(helper)
    nick, shown = "peer" + chr(0x202E) + "x", "peer<U+202E>x"
    server.rename("peer", nick)
    weechat.wait_for("Your peer is now")
    receive(helper, "hello")
    weechat.type("mine")
    helper.emit("chat_status", id=1, status="queued", reason="\x19F05why")
    wait_until(lambda: "<U+0019>F05why" in weechat.get("title"), "the reason")
    assert shown in weechat.get("title")
    assert find(weechat, "hello")["prefix"] == shown


def test_own_nick_without_a_server(weechat: WeeChat, helper: FakeHelper) -> None:
    """The column is never empty."""
    weechat.use(helper)
    weechat.command("/disconnect t")
    weechat.type("hello")
    assert find(weechat, "hello")["prefix"] == "you (waiting)"


def test_other_buffers_work_as_before(
    weechat: WeeChat, helper: FakeHelper, server: IrcServer
) -> None:
    """Enter is only different in the chut buffer."""
    weechat.use(helper)
    weechat.command("/join #room", "irc.server.t")
    wait_until(lambda: "irc.t.#room" in weechat.buffers(), "the channel")
    assert weechat.type("hello room", "irc.t.#room") == ""
    wait_until(lambda: any("hello room" in str(each) for each in server.messages()), "the message")
    assert not helper.sent("send_chat")


def test_text_that_is_not_utf8(weechat: WeeChat, helper: FakeHelper) -> None:
    """It can come through WeeChat's pipe for commands, and is shown as it is sent."""
    weechat.use(helper)
    (pipe,) = weechat.home.rglob("weechat_fifo_*")
    pipe.write_bytes(b"python.chut *caf\xe9 au lait\n")
    wait_until(lambda: helper.sent("send_chat"), "the message")
    (sent,) = helper.sent("send_chat")
    assert sent["text"].endswith(" au lait")
    assert find(weechat, sent["text"])


def test_first_pin(weechat: WeeChat, helper: FakeHelper) -> None:
    """The answer names what comes next."""
    weechat.use(helper)
    helper.emit("session", state="none", epoch=None, chat_paused=False)
    weechat.wait_for("There is no session")
    weechat.command(f"/chut pin {THEIRS}")
    helper.wait_for_command(type="pin", fingerprint=THEIRS)
    helper.emit("pinned", fingerprint=THEIRS, role="B")
    weechat.wait_for(THEIRS)
    assert weechat.shown("/chut start") == 1
    weechat.command(f"/chut pin {MINE}")
    weechat.wait_for("-replace")
    assert len(helper.sent("pin")) == 1


def test_second_pin(weechat: WeeChat, helper: FakeHelper) -> None:
    """The helper would delete the session."""
    weechat.use(helper)
    helper.emit("hello", v=1, fingerprint=MINE, role="A")
    helper.emit("session", state="active", epoch=1, chat_paused=False)
    weechat.wait_for("The session is active")
    weechat.command(f"/chut pin {THEIRS}")
    weechat.wait_for("deletes the session")
    weechat.command("/chut")
    assert weechat.shown("side A")
    assert not helper.sent("pin")
    weechat.command(f"/chut pin -replace {THEIRS}")
    helper.wait_for_command(type="pin", fingerprint=THEIRS)


def test_pin_before_the_helper_has_answered(weechat: WeeChat, helper: FakeHelper) -> None:
    """The script does not know yet whether a peer is pinned."""
    weechat.command(f"/set plugins.var.python.chut.helper {helper.program}")
    weechat.command(f"/set plugins.var.python.chut.state_dir {helper.state}")
    weechat.command("/chut peer t peer")
    helper.wait_for_command(type="status")
    weechat.command(f"/chut pin {THEIRS}")
    weechat.wait_for("has not answered yet")
    assert not helper.sent("pin")


@pytest.mark.parametrize("command", [f"pin -replace {THEIRS}", f"pin {THEIRS}", "start", "rekey"])
def test_commands_without_a_helper(weechat: WeeChat, helper: FakeHelper, command: str) -> None:
    """They do not wait for the next start."""
    weechat.use(helper)
    helper.end()
    weechat.wait_for(ENDED)
    weechat.command(f"/chut {command}")
    weechat.wait_for("the helper does not run")
    helper.commands.clear()
    weechat.command("/chut restart")
    helper.hello(starts=2)
    helper.wait_for_command(type="status")
    assert [entry["type"] for entry in helper.commands] == ["hello", "irc_state", "status"]


def test_offer(weechat: WeeChat, helper: FakeHelper) -> None:
    """Shown with its age, and accepted only by the user."""
    weechat.use(helper)
    helper.commands.clear()
    helper.emit("offer", fingerprint=THEIRS, created=int(time.time()) - 3 * 86400)
    weechat.wait_for("3 days")
    (line,) = [line for line in weechat.lines() if "3 days" in line["message"]]
    assert THEIRS in line["message"]
    assert "/chut start" in line["message"]
    assert "notify_private" in line["tags"]
    time.sleep(0.3)
    assert helper.commands == []
    weechat.command("/chut start")
    helper.wait_for_command(type="start")


def test_states_and_updates(weechat: WeeChat, helper: FakeHelper) -> None:
    """Every new state is shown once, in words and in the title."""
    weechat.use(helper)
    asked = "Starting the session. Both of you must type /chut start, then it takes about a minute"
    shown = {
        "none": "There is no session",
        "waiting_for_offer": asked,
        "offered": asked,
        "welcoming": "Waiting for your peer to confirm the new session",
        "active": "The session is active",
        "updating": "The keys are being replaced",
    }
    for state, text in shown.items():
        before = weechat.shown(text)
        for _ in range(2):
            helper.emit("session", state=state, epoch=None, chat_paused=False)
        helper.emit("error", code="refused", message=f"after {state}", fatal=False)
        weechat.wait_for(f"after {state}")
        assert weechat.shown(text) == before + 1
    assert "keys are being replaced" in weechat.get("title")
    weechat.command("/chut rekey")
    helper.wait_for_command(type="rekey")
    helper.emit("updated", epoch=7)
    weechat.wait_for("The keys were replaced (epoch 7)")


def test_status(weechat: WeeChat, helper: FakeHelper, server: IrcServer) -> None:
    """Everything at a glance."""
    weechat.use(helper)
    helper.emit("pinned", fingerprint=THEIRS, role="B")
    helper.emit("session", state="active", epoch=3, chat_paused=False)
    weechat.wait_for("The session is active")
    server.rename("peer", "peer2")
    weechat.type("hello")
    weechat.wait_for("Your peer is now peer2")
    count = len(weechat.lines())
    weechat.command("/chut")
    status = "\n".join(line["message"] for line in weechat.lines()[count:])
    for part in [
        "Guard: on",
        MINE,
        "peer2 on t",
        "saved as peer",
        "side B",
        "running",
        "active",
        "epoch 3",
    ]:
        assert part in status
    assert "Waiting messages: 1" in status


def test_error_while_showing(tmp_path: Path, server: IrcServer, helper: FakeHelper) -> None:
    """The report has none of the text, and the next message is shown."""
    script = (ROOT / "chut.py").read_text()
    start = "def action_of(text: str) -> str | None:\n"
    assert start in script
    broken = script.replace(start, f'{start}    if "bad" in text: raise ValueError(text)\n')
    with WeeChat(tmp_path / "me", server, script=broken) as weechat:
        weechat.use(helper)
        receive(helper, "bad words")
        receive(helper, "good words", seq=2)
        weechat.wait_for("good words")
        assert weechat.shown("Internal error: ValueError") == 1
        assert not weechat.shown("bad")
        assert weechat.type("bad words") == "bad words"
        helper.emit("session", state="active", epoch=1, chat_paused=False)
        weechat.wait_for("The session is active")
        assert "waiting" not in weechat.get("title")
        assert not helper.sent("send_chat")


def test_error_while_entering(tmp_path: Path, server: IrcServer, helper: FakeHelper) -> None:
    """Enter does nothing in the chut buffer then, and works elsewhere."""
    script = (ROOT / "chut.py").read_text()
    start = "def read_input(text: str) -> Chat | Entered:\n"
    assert start in script
    broken = script.replace(start, f"{start}    raise ValueError(text)\n")
    with WeeChat(tmp_path / "me", server, script=broken) as weechat:
        weechat.use(helper)
        assert weechat.type("secret words") == "secret words"
        weechat.wait_for("Internal error: ValueError")
        assert not helper.sent("send_chat")
        weechat.type("/print elsewhere", "irc.server.t")
        weechat.wait_for("elsewhere", "irc.server.t")
        weechat.command("/upgrade -save")
        assert (weechat.home / "weechat.upgrade").exists()
        assert not weechat.files_with("secret words")
