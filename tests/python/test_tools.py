"""The tools of the tests can see what they are meant to see."""

from pathlib import Path

from irc_server import IrcServer
from weechat_driver import WeeChat


def test_plaintext_is_seen_without_the_script(tmp_path: Path, server: IrcServer) -> None:
    """Otherwise a test that finds no plaintext would prove nothing."""
    with WeeChat(tmp_path / "me", server, script=None) as weechat:
        weechat.command("/query -server t peer")
        assert weechat.type("typed words", "irc.t.peer") == ""
        weechat.command("/msg -server t peer other words")
        server.wait_for_message("PRIVMSG peer :typed words")
        server.wait_for_message("PRIVMSG peer :other words")
        server.say("peer", "me", "their words")
        weechat.wait_for("their words", "irc.t.peer")
    for words in ["typed words", "other words", "their words"]:
        assert len(weechat.files_with(words)) == 1


def test_upgrade_and_restart(tmp_path: Path, server: IrcServer) -> None:
    """The probe is there again afterwards."""
    with WeeChat(tmp_path / "me", server, script=None) as weechat:
        weechat.upgrade()
        assert "irc.server.t" in weechat.buffers()
        weechat.quit()
        weechat.start()
        assert "irc.server.t" in weechat.buffers()


def test_without_monitor(tmp_path: Path) -> None:
    """WeeChat then asks with ISON."""
    with (
        IrcServer(monitor=False) as server,
        WeeChat(tmp_path / "me", server, script=None) as weechat,
    ):
        weechat.command("/notify add peer t")
        weechat.wait_for("peer is offline", "irc.server.t")
        assert any(line.startswith("ISON") for _, line in server.received)
