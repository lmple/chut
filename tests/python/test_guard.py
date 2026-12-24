"""Plaintext never reaches the peer (WEE-15 to WEE-17)."""

from collections.abc import Iterator
from pathlib import Path

import pytest
from fake_helper import FakeHelper
from irc_server import IrcServer
from waiting import wait_until
from weechat_driver import CHUT, ROOT, WeeChat

SERVER = "irc.server.t"
QUERY = "irc.t.peer"
CHANNEL = "irc.t.#chan"
FRAME = "chut1:0123456789abcdef:1:2:QUJD"
HINT = "Not sent: this would not be encrypted"
STOPPED = "was stopped"

# Everything that WeeChat has for writing to someone, and ways to hide it in other commands.
WAYS = [
    "/msg peer zurbagan",
    "/msg PEER zurbagan",
    "/msg -server t peer zurbagan",
    "/msg a,peer zurbagan",
    "/msg peer!u@h zurbagan",
    "/msg @peer zurbagan",
    "/query peer zurbagan",
    "/query -noswitch -server t peer,x zurbagan",
    "/notice peer zurbagan",
    "/ctcp peer foo zurbagan",
    "/dcc chat peer zurbagan",
    "/quote PRIVMSG peer :zurbagan",
    "/quote -server t @a=b :x privmsg x,Peer :zurbagan",
    "/quote NOTICE peer :zurbagan",
    "/quote CPRIVMSG peer #chan :zurbagan",
    "/quote \rPRIVMSG peer :zurbagan",
    "/quote JOIN #chan\rPRIVMSG peer :zurbagan",
    "/m peer zurbagan",
    "/allpv /me zurbagan",
    "/allserv /msg peer zurbagan",
    "/eval /msg peer zurbagan",
    "/repeat 1 /msg peer zurbagan",
    "/command -buffer irc.t.peer * /me zurbagan",
    f"/msg peer {FRAME}zurbagan",
]
WAYS_IN_QUERY = ["/me zurbagan", "/say zurbagan", "/msg * zurbagan", "/ctcp * foo zurbagan"]


@pytest.fixture
def chatting(weechat: WeeChat, helper: FakeHelper) -> WeeChat:
    """Return a WeeChat with a peer, their query and a channel."""
    weechat.use(helper)
    prepare(weechat)
    return weechat


def prepare(weechat: WeeChat) -> None:
    """Open a query and a channel."""
    weechat.command("/query -server t peer", SERVER)
    weechat.command("/join #chan", SERVER)
    wait_until(lambda: {QUERY, CHANNEL} <= set(weechat.buffers()), "query and channel")


@pytest.fixture(params=[False, True], ids=["plain", "echo"])
def either_server(request: pytest.FixtureRequest) -> Iterator[IrcServer]:
    """Serve without and with sending messages back."""
    with IrcServer(echo=request.param) as server:
        server.appear("peer")
        yield server


def shown(weechat: WeeChat, text: str) -> list[str]:
    """Return the buffers that show a text."""
    return [name for name in weechat.buffers() if weechat.shown(text, name)]


def hints(weechat: WeeChat) -> int:
    """Count the hints in all buffers."""
    return sum(weechat.shown(HINT, name) for name in weechat.buffers())


def broken(old: str, new: str) -> str:
    """Return chut.py with a mistake."""
    script = (ROOT / "chut.py").read_text()
    assert script.count(old) == 1
    return script.replace(old, new)


FIRST_CHECK = "def command_targets(text: str, server: str, here: str) -> tuple[str, list[str]]:\n"
SECOND_CHECK = "def must_stop(line: str, guarded: frozenset[str], sending: str | None) -> bool:\n"
QUERY_CHECK = "    def stops_text(self, buffer: str) -> bool:\n"


def test_every_command_is_stopped(chatting: WeeChat, server: IrcServer) -> None:
    """It is not sent, not shown as sent and not logged, and there is a hint."""
    ways = [(way, SERVER) for way in WAYS] + [(way, QUERY) for way in WAYS + WAYS_IN_QUERY]
    for way, buffer in ways:
        before = hints(chatting)
        chatting.command(way, buffer)
        assert hints(chatting) == before + 1, way
        assert not shown(chatting, "zurbagan"), way
    chatting.command("/msg other harmless", SERVER)
    server.wait_for_message("PRIVMSG other :harmless")
    assert server.messages() == ["PRIVMSG other :harmless"]
    assert not any("zurbagan" in line for _, line in server.received)
    assert not chatting.shown(STOPPED)
    chatting.quit()
    assert not chatting.files_with("zurbagan")


def test_second_check_alone(tmp_path: Path, either_server: IrcServer, helper: FakeHelper) -> None:
    """Whatever the first one overlooks does not reach the server, and is reported."""
    script = broken(FIRST_CHECK, FIRST_CHECK + '    return server, [""]\n')
    with WeeChat(tmp_path / "me", either_server, script=script) as weechat:
        weechat.use(helper)
        prepare(weechat)
        ways = [(way, SERVER) for way in WAYS if "\r" not in way]
        ways += [(way, QUERY) for way in WAYS_IN_QUERY]
        # As a relay does it, or another script.
        ways += [("zurbagan", QUERY), ("zurbagan one\nzurbagan two", QUERY)]
        for way, buffer in ways:
            before = weechat.shown(STOPPED)
            weechat.command(way, buffer)
            assert weechat.shown(STOPPED) > before, way
        weechat.command("/msg other harmless", SERVER)
        either_server.wait_for_message("PRIVMSG other :harmless")
        leaked = [line for _, line in either_server.received if "zurbagan" in line]
        # Those to a and x are for someone else.
        assert {line.split(" ")[1] for line in leaked} <= {"a", "x"}
        assert not weechat.shown("zurbagan")


def test_text_typed_in_the_query(chatting: WeeChat, server: IrcServer) -> None:
    """It stays in the input line, and the hint says where to write."""
    for text in ["zurbagan", "//zurbagan", "/usr/zurbagan", "zurbagan\nmore", "/names\nzurbagan"]:
        before = chatting.shown(HINT, QUERY)
        assert chatting.type(text, QUERY) == text
        assert chatting.shown(HINT, QUERY) == before + 1
    (*_, line) = [line["message"] for line in chatting.lines(QUERY)]
    assert "chut buffer" in line
    assert "/chut guard off" in line
    chatting.command("/input split_return", QUERY)
    assert chatting.get("input", QUERY) == "/names\nzurbagan"
    assert chatting.type("/print fine", QUERY) == ""
    assert chatting.shown("fine", QUERY)
    before = hints(chatting)
    assert chatting.type("", QUERY) == ""
    assert hints(chatting) == before
    assert server.messages() == []
    assert not shown(chatting, "zurbagan")


def test_typed_command_stays_out_of_the_history(chatting: WeeChat) -> None:
    """It can be typed anywhere, and /upgrade would write it to a file."""
    for text in ["/msg peer zurbagan", "/names\n/msg peer zurbagan"]:
        assert chatting.type(text, CHANNEL) == text
        assert chatting.shown(HINT, CHANNEL)
        chatting.command("/input delete_line", CHANNEL)
    chatting.type("/print known command", CHANNEL)
    chatting.command("/upgrade -save")
    assert chatting.files_with("known command")
    assert not chatting.files_with("zurbagan")


def test_query_in_another_spelling(chatting: WeeChat) -> None:
    """The server treats it as the same nick."""
    chatting.command("/buffer close", QUERY)
    chatting.command("/query PEER", SERVER)
    assert chatting.type("zurbagan", "irc.t.PEER") == "zurbagan"


def test_frame_sent_by_hand(chatting: WeeChat, helper: FakeHelper, server: IrcServer) -> None:
    """Only the script sends frames, also right after it has sent the same one."""
    helper.emit("send_line", text=FRAME)
    server.wait_for_message(f"PRIVMSG peer :{FRAME}")
    chatting.command(f"/msg peer {FRAME}", SERVER)
    assert hints(chatting) == 1
    chatting.command(FRAME, QUERY)
    assert chatting.shown(STOPPED) == 1
    assert len(server.messages()) == 1


def test_command_in_the_middle_of_chat(chatting: WeeChat, helper: FakeHelper) -> None:
    """In the chut buffer it is encrypted like the rest."""
    text = "try this:\n/msg peer hello"
    assert chatting.type(text) == ""
    helper.wait_for_command(type="send_chat", id=1, text=text)


def test_command_typed_in_the_chut_buffer(chatting: WeeChat, server: IrcServer) -> None:
    """The guard is the same everywhere."""
    assert chatting.type("/msg peer zurbagan") == "/msg peer zurbagan"
    assert chatting.shown(HINT) == 1
    assert server.messages() == []


def test_others_are_not_affected(chatting: WeeChat, server: IrcServer) -> None:
    """Channels, other nicks and other servers."""
    chatting.type("peer: hello", CHANNEL)
    chatting.command("/me waves", CHANNEL)
    chatting.command("/msg peer2 hello", QUERY)
    chatting.command("/notice @#chan hello", QUERY)
    expected = [
        "PRIVMSG #chan :peer: hello",
        "PRIVMSG #chan :\x01ACTION waves\x01",
        "PRIVMSG peer2 :hello",
        "NOTICE @#chan :hello",
    ]
    for line in expected:
        server.wait_for_message(line)
    with IrcServer() as elsewhere:
        chatting.command(f"/server add u 127.0.0.1/{elsewhere.port} -notls -nicks=me")
        chatting.command("/connect u")
        chatting.wait_for("are supported", "irc.server.u")
        chatting.command("/msg -server u peer one", QUERY)
        chatting.command("/msg peer two", "irc.server.u")
        chatting.command("/quote PRIVMSG peer :three", "irc.server.u")
        for word in ["one", "two", "three"]:
            elsewhere.wait_for_message(f"PRIVMSG peer :{word}")
        chatting.command("/query peer", "irc.server.u")
        assert chatting.type("four", "irc.u.peer") == ""
        elsewhere.wait_for_message("PRIVMSG peer :four")
        chatting.command("/msg -server t peer zurbagan", "irc.server.u")
    assert server.messages() == expected
    assert hints(chatting) == 1


def test_text_that_is_not_utf8(chatting: WeeChat, server: IrcServer) -> None:
    """WeeChat passes it as bytes. Others get it unchanged, and the peer does not get it."""
    (pipe,) = chatting.home.rglob("weechat_fifo_*")
    pipe.write_bytes(b"irc.t.peer *caf\xe9 zurbagan\nirc.t.#chan *caf\xe9 au lait\n")
    chatting.wait_for("au lait", CHANNEL)
    wait_until(server.messages, "the message to the channel")
    (line,) = server.messages()
    assert line.encode("utf-8", "surrogateescape") == b"PRIVMSG #chan :caf\xe9 au lait"
    assert chatting.shown(STOPPED) == 1


def test_server_renames_the_peer(chatting: WeeChat, server: IrcServer) -> None:
    """The old name stays guarded, because the server can lie."""
    server.rename("peer", "new")
    chatting.wait_for("Your peer is now new")
    wait_until(lambda: "irc.t.new" in chatting.buffers(), "the query with its new name")
    chatting.command("/msg peer zurbagan", SERVER)
    chatting.command("/msg new zurbagan", SERVER)
    assert chatting.type("zurbagan", "irc.t.new") == "zurbagan"
    chatting.command("zurbagan", "irc.t.new")
    assert hints(chatting) == 3
    assert chatting.shown(STOPPED) == 1
    assert server.messages() == []


def test_guard_stands_without_a_helper(
    chatting: WeeChat, helper: FakeHelper, server: IrcServer
) -> None:
    """Just then the user could look for another way."""
    helper.end()
    chatting.wait_for("The helper has stopped")
    chatting.type("zurbagan", QUERY)
    chatting.command("zurbagan", QUERY)
    chatting.command("/msg peer zurbagan", SERVER)
    chatting.command("/msg other harmless", SERVER)
    server.wait_for_message("PRIVMSG other :harmless")
    assert server.messages() == ["PRIVMSG other :harmless"]


def test_guard_off_and_on(chatting: WeeChat, helper: FakeHelper, server: IrcServer) -> None:
    """Always visible, and frames are sent either way."""
    chatting.command("/chut")
    assert chatting.shown("Guard: on") == 1
    assert "guard off" not in chatting.get("title")
    chatting.command("/chut guard off")
    assert chatting.shown("The guard is off") == 1
    assert "guard off" in chatting.get("title")
    chatting.command("/chut")
    assert chatting.shown("Guard: off") == 1
    assert chatting.type("on purpose", QUERY) == ""
    server.wait_for_message("PRIVMSG peer :on purpose")
    helper.emit("send_line", text=FRAME)
    server.wait_for_message(f"PRIVMSG peer :{FRAME}")
    chatting.type("encrypted")
    helper.wait_for_command(type="send_chat", id=1, text="encrypted")
    chatting.command("/chut guard on")
    assert chatting.shown("The guard is on") == 1
    assert "guard off" not in chatting.get("title")
    chatting.command("/msg peer zurbagan", SERVER)
    helper.emit("send_line", text=FRAME + "x")
    server.wait_for_message(f"PRIVMSG peer :{FRAME}x")
    assert len(server.messages()) == 3


def test_guard_is_on_again_after_loading(chatting: WeeChat, server: IrcServer) -> None:
    """Off is never saved."""
    chatting.command("/chut guard off")
    chatting.command("/save")
    chatting.command("/python reload chut")
    assert chatting.type("zurbagan", QUERY) == "zurbagan"
    chatting.command("zurbagan", QUERY)
    assert "guard off" not in chatting.get("title")
    assert server.messages() == []


def test_automatic_replies(chatting: WeeChat, server: IrcServer) -> None:
    """The peer can ask for many, but not fill the buffer with reports."""
    for _ in range(20):
        server.say("peer", "me", "\x01VERSION\x01")
    server.say("other", "me", "\x01VERSION\x01")
    wait_until(server.messages, "the reply to the other one")
    assert [line.split(" ")[1] for line in server.messages()] == ["other"]
    assert chatting.shown(STOPPED) == 1
    # What the user sends is always reported.
    for count in [2, 3]:
        chatting.command("zurbagan", QUERY)
        assert chatting.shown(STOPPED) == count


def test_error_in_the_second_check(tmp_path: Path, server: IrcServer, helper: FakeHelper) -> None:
    """Nothing is sent, and the report has no text."""
    script = broken(SECOND_CHECK, SECOND_CHECK + "    raise ValueError(line)\n")
    with WeeChat(tmp_path / "me", server, script=script) as weechat:
        weechat.use(helper)
        prepare(weechat)
        weechat.command("zurbagan", QUERY)
        weechat.wait_for("Internal error: ValueError")
        weechat.command("/print fence", CHUT)
        assert not shown(weechat, "zurbagan")
        weechat.command("/quote PING fence", SERVER)
        wait_until(lambda: any("fence" in line for _, line in server.received), "the fence")
        assert server.messages() == []
        weechat.quit()
        assert not weechat.files_with("zurbagan")


@pytest.mark.parametrize(
    ("check", "mistake"),
    [
        (FIRST_CHECK, '    if "zurbagan" in text: raise ValueError(text)\n'),
        (QUERY_CHECK, '        raise ValueError("zurbagan")\n'),
    ],
    ids=["commands", "query"],
)
def test_error_in_the_first_check(
    tmp_path: Path, server: IrcServer, helper: FakeHelper, check: str, mistake: str
) -> None:
    """Nothing is sent or shown as sent, and the user can still unload the script."""
    script = broken(check, check + mistake)
    with WeeChat(tmp_path / "me", server, script=script) as weechat:
        weechat.use(helper)
        prepare(weechat)
        weechat.type("zurbagan", QUERY)
        weechat.type("/msg peer zurbagan", QUERY)
        weechat.command("/msg peer zurbagan", SERVER)
        assert server.messages() == []
        assert not shown(weechat, "zurbagan")
        weechat.type("/python unload chut", QUERY)
        weechat.type("now unguarded", QUERY)
        server.wait_for_message("PRIVMSG peer :now unguarded")
