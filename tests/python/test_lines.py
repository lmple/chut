"""Lines between IRC and the helper (WEE-1, WEE-2, WEE-5 to WEE-7)."""

from pathlib import Path

import pytest
from fake_helper import FakeHelper
from irc_server import IrcServer
from waiting import wait_until
from weechat_driver import WeeChat

FRAME = "chut1:0123456789abcdef:1:2:QUJD"
QUERY = "irc.t.peer"


def state(connected: bool, target: str = "peer") -> dict[str, object]:
    """Return the command that tells the helper about IRC."""
    return {"type": "irc_state", "connected": connected, "target": target, "prefix_len": None}


def numbered(number: int) -> str:
    """Return a frame that can be told from others."""
    return f"chut1:0123456789abcdef:{number}:64:QUJD"


def test_frames_of_the_peer(weechat: WeeChat, helper: FakeHelper, server: IrcServer) -> None:
    """They reach the helper in order, and WeeChat neither shows nor logs them."""
    weechat.use(helper)
    for number in range(10, 60):
        server.say("Peer", "me", numbered(number))
    wait_until(lambda: len(helper.sent("irc_line")) == 50, "50 lines at the helper")
    assert [line["text"] for line in helper.sent("irc_line")] == [
        numbered(number) for number in range(10, 60)
    ]
    assert QUERY not in weechat.buffers()
    weechat.quit()
    assert not weechat.files_with("0123456789abcdef")


def test_other_lines_stay_in_weechat(
    weechat: WeeChat, helper: FakeHelper, server: IrcServer
) -> None:
    """Frames of others, in channels, and ordinary messages of the peer."""
    weechat.use(helper)
    weechat.command("/join #chan", "irc.server.t")
    weechat.wait_for("Channel #chan", "irc.t.#chan")
    server.say("other", "me", numbered(11))
    server.say("peer", "#chan", numbered(12))
    server.say("peer", "me", "good morning")
    server.say("peer", "me", "it starts with :chut1:")
    weechat.wait_for(numbered(11), "irc.t.other")
    weechat.wait_for(numbered(12), "irc.t.#chan")
    weechat.wait_for("good morning", QUERY)
    weechat.wait_for("it starts with", QUERY)
    assert not weechat.shown("good morning")
    assert not helper.sent("irc_line")


def test_same_nick_on_another_server(weechat: WeeChat, helper: FakeHelper) -> None:
    """It can be anyone, also after that server was the chosen one."""
    weechat.use(helper)
    with IrcServer() as elsewhere:
        elsewhere.appear("peer")
        weechat.command(f"/server add u 127.0.0.1/{elsewhere.port} -notls -nicks=me")
        weechat.command("/chut peer u peer")
        helper.wait_for_command(**state(False))
        weechat.command("/connect u")
        wait_until(lambda: len(helper.sent("irc_state")) == 3, "the connection")
        weechat.command("/chut peer t peer")
        weechat.command("/chut peer t peer")
        helper.commands.clear()
        elsewhere.say("peer", "me", numbered(11))
        weechat.wait_for(numbered(11), "irc.u.peer")
        weechat.command("/notify add peer u")
        weechat.wait_for("peer is connected", "irc.server.u")
        elsewhere.leave("peer")
        weechat.wait_for("peer has quit", "irc.server.u")
        elsewhere.rename("peer", "new")
        elsewhere.disconnect()
        weechat.wait_for("disconnected from server", "irc.server.u")
    assert not helper.commands


def test_lines_that_are_not_utf8(weechat: WeeChat, helper: FakeHelper, server: IrcServer) -> None:
    """Old programs still send them. Without a character set, WeeChat passes on bytes."""
    weechat.command('/set charset.default.decode ""')
    weechat.use(helper)
    latin = chr(0xDCE9)
    server.say("other", "me", f"caf{latin}")
    server.say("peer", "me", f"caf{latin}")
    server.say("peer", "me", f"{FRAME}{latin}")
    server.say("peer", "me", FRAME)
    helper.wait_for_command(type="irc_line", text=FRAME)
    assert len(helper.sent("irc_line")) == 2
    weechat.wait_for("caf", "irc.t.other")
    weechat.wait_for("caf", QUERY)
    assert not weechat.shown("Internal error")


def test_helper_sends(weechat: WeeChat, helper: FakeHelper, server: IrcServer) -> None:
    """The line arrives as it is, and is not shown."""
    weechat.use(helper)
    helper.emit("send_line", text=FRAME)
    server.wait_for_message(f"PRIVMSG peer :{FRAME}")
    assert server.messages() == [f"PRIVMSG peer :{FRAME}"]
    assert QUERY not in weechat.buffers()
    assert not weechat.shown("chut1:", "irc.server.t")


@pytest.mark.parametrize("text", ["secret", f"{FRAME} secret", f"{FRAME}\r\nPRIVMSG x :secret", ""])
def test_wrong_line_is_not_sent(
    weechat: WeeChat, helper: FakeHelper, server: IrcServer, text: str
) -> None:
    """It is reported without its text, and the next one is sent."""
    weechat.use(helper)
    helper.emit("send_line", text=text)
    helper.emit("send_line", text=FRAME)
    server.wait_for_message(f"PRIVMSG peer :{FRAME}")
    assert len(server.messages()) == 1
    assert weechat.shown("not a line of chut") == 1
    assert not weechat.shown("secret")


def test_other_events_are_not_sent(weechat: WeeChat, helper: FakeHelper, server: IrcServer) -> None:
    """Even if they contain a frame."""
    weechat.use(helper)
    helper.emit("chat", seq=1, text=FRAME, late=False)
    helper.emit("error", code="refused", message=FRAME, fatal=False)
    helper.emit("news", text=FRAME)
    helper.emit("send_line", text=numbered(12))
    server.wait_for_message(f"PRIVMSG peer :{numbered(12)}")
    assert len(server.messages()) == 1


def test_own_frames_come_back(tmp_path: Path, helper: FakeHelper) -> None:
    """A server with echo-message sends them to their author as well."""
    with IrcServer(echo=True) as server:
        server.appear("peer")
        with WeeChat(tmp_path / "me", server) as weechat:
            weechat.use(helper)
            helper.emit("send_line", text=FRAME)
            server.wait_for_message(f"PRIVMSG peer :{FRAME}")
            weechat.command("/join #chan", "irc.server.t")
            weechat.wait_for("Channel #chan", "irc.t.#chan")
            weechat.type(numbered(12), "irc.t.#chan")
            weechat.wait_for(numbered(12), "irc.t.#chan")
            assert QUERY not in weechat.buffers()
            assert not weechat.shown("chut1:", "irc.server.t")
            assert not helper.sent("irc_line")


def test_frames_without_a_helper(weechat: WeeChat, helper: FakeHelper, server: IrcServer) -> None:
    """They are lost, which is said once and not a hundred times."""
    weechat.use(helper)
    helper.end()
    weechat.wait_for("The helper has stopped")
    for _ in range(100):
        server.say("peer", "me", FRAME)
    server.say("peer", "me", "ordinary")
    weechat.wait_for("ordinary", QUERY)
    assert weechat.shown("being lost") == 1
    assert weechat.shown("chut1:", QUERY) == 0


def test_presence(weechat: WeeChat, helper: FakeHelper, server: IrcServer) -> None:
    """The helper pauses while the peer is away, and the user is told."""
    weechat.use(helper)
    helper.wait_for_command(**state(True))
    server.leave("peer")
    helper.wait_for_command(**state(False))
    weechat.wait_for("offline")
    server.appear("peer")
    wait_until(lambda: helper.sent("irc_state")[-1]["connected"], "the return")
    weechat.wait_for("online again")
    assert len(helper.sent("irc_state")) == 3


def test_others_come_and_go(weechat: WeeChat, helper: FakeHelper, server: IrcServer) -> None:
    """Only the peer matters."""
    server.appear("friend")
    weechat.command("/notify add friend t")
    weechat.use(helper)
    weechat.wait_for("friend is connected", "irc.server.t")
    server.leave("friend")
    weechat.wait_for("friend has quit", "irc.server.t")
    server.rename("other", "another")
    server.say("other", "me", FRAME)
    weechat.wait_for(FRAME, "irc.t.other")
    assert helper.sent("irc_state") == [state(True)]


def test_connection_lost(weechat: WeeChat, helper: FakeHelper, server: IrcServer) -> None:
    """The helper is told both times."""
    weechat.use(helper)
    server.disconnect()
    helper.wait_for_command(**state(False))
    weechat.connect()
    wait_until(lambda: helper.sent("irc_state")[-1]["connected"], "the connection")


def test_frame_before_the_news(tmp_path: Path, helper: FakeHelper) -> None:
    """Without MONITOR, WeeChat learns of the return only within a minute."""
    with IrcServer(monitor=False) as server, WeeChat(tmp_path / "me", server) as weechat:
        weechat.use(helper)
        weechat.wait_for("offline")
        wait_until(lambda: not helper.sent("irc_state")[-1]["connected"], "the pause")
        server.appear("peer")
        server.say("peer", "me", FRAME)
        wait_until(lambda: helper.sent("irc_state")[-1]["connected"], "the end of the pause")


def test_known_presence_after_loading(
    weechat: WeeChat, helper: FakeHelper, server: IrcServer
) -> None:
    """WeeChat does not repeat its signals for a script that was loaded later."""
    weechat.use(helper)
    server.leave("peer")
    helper.wait_for_command(**state(False))
    helper.commands.clear()
    weechat.command("/python reload chut")
    helper.hello(starts=2)
    helper.wait_for_command(type="status")
    assert helper.sent("irc_state") == [state(False)]


def test_no_such_nick(weechat: WeeChat, helper: FakeHelper, server: IrcServer) -> None:
    """The lines are lost, and only answers about chut's own lines count."""
    weechat.use(helper)
    server.everyone(":server 401 me peer :first answer")
    weechat.wait_for("first answer", "irc.server.t")
    helper.emit("send_line", text=FRAME)
    server.wait_for_message(f"PRIVMSG peer :{FRAME}")
    server.everyone(":server 401 me other :second answer")
    weechat.wait_for("second answer", "irc.server.t")
    assert not weechat.shown("lost")
    for _ in range(5):
        server.everyone(":server 401 me PEER :third answer")
    weechat.wait_for("lost")
    server.everyone(":server 401 me other :last answer")
    weechat.wait_for("last answer", "irc.server.t")
    assert weechat.shown("lost") == 1


def test_no_such_followed_nick(weechat: WeeChat, helper: FakeHelper, server: IrcServer) -> None:
    """Without a shared channel, this is the only sign that it is gone."""
    weechat.use(helper)
    server.rename("peer", "new")
    helper.wait_for_command(**state(True, "new"))
    server.everyone(":server 401 me new :No such nick")
    helper.wait_for_command(**state(False))


def test_another_server_connects(weechat: WeeChat, helper: FakeHelper) -> None:
    """It does not stand in for the chosen one."""
    weechat.use(helper)
    weechat.command("/disconnect t")
    helper.wait_for_command(**state(False))
    with IrcServer() as elsewhere:
        weechat.command(f"/server add u 127.0.0.1/{elsewhere.port} -notls -nicks=me")
        weechat.command("/connect u")
        weechat.wait_for("are supported", "irc.server.u")
        weechat.command("/join #chan", "irc.server.u")
        weechat.wait_for("Channel #chan", "irc.u.#chan")
        assert helper.sent("irc_state")[-1] == state(False)


def test_nick_change(weechat: WeeChat, helper: FakeHelper, server: IrcServer) -> None:
    """Frames go to the new nick and come from it, until it is gone."""
    weechat.use(helper)
    server.rename("peer", "peer_away")
    helper.wait_for_command(**state(True, "peer_away"))
    weechat.wait_for("peer_away")
    helper.emit("send_line", text=FRAME)
    server.wait_for_message(f"PRIVMSG peer_away :{FRAME}")
    server.say("peer", "me", numbered(11))
    server.say("peer_away", "me", numbered(12))
    helper.wait_for_command(type="irc_line", text=numbered(12))
    assert len(helper.sent("irc_line")) == 1
    server.leave("peer_away")
    helper.wait_for_command(**state(False))
    server.appear("peer")
    wait_until(lambda: helper.sent("irc_state")[-1] == state(True), "the saved nick")
    weechat.quit()
    assert not weechat.files_with('nick = "peer_away"')


def test_new_nick_that_is_none(weechat: WeeChat, helper: FakeHelper, server: IrcServer) -> None:
    """A server could otherwise direct the lines to a channel."""
    weechat.use(helper)
    server.everyone(":peer!u@host NICK :#chan")
    weechat.wait_for("does not follow")
    helper.emit("send_line", text=FRAME)
    server.wait_for_message(f"PRIVMSG peer :{FRAME}")


def test_peer_command(weechat: WeeChat, helper: FakeHelper, server: IrcServer) -> None:
    """Only an existing server is taken, and only one list entry of the script stays."""
    server.appear("friend")
    server.appear("third")
    weechat.command("/notify add friend t")
    weechat.command("/chut peer nowhere peer")
    weechat.wait_for("nowhere")
    assert helper.starts == 0
    weechat.use(helper)
    weechat.command("/chut peer t friend")
    helper.wait_for_command(**state(True, "friend"))
    weechat.command("/chut peer t peer")
    weechat.command("/chut peer t third")
    assert helper.starts == 1
    weechat.quit()
    (line,) = [
        line
        for line in (weechat.home / "irc.conf").read_text().splitlines()
        if line.startswith("t.notify")
    ]
    assert sorted(line.partition('"')[2].rstrip('"').split(",")) == ["friend", "third"]
