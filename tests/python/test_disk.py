"""Chat never reaches a file (WEE-8)."""

from pathlib import Path

import pytest
from fake_helper import FakeHelper
from irc_server import IrcServer
from waiting import wait_until
from weechat_driver import CHUT, WeeChat

SENT = "Zurbagan sent"
RECEIVED = "Zurbagan received"
LEFT = "Zurbagan left in the input line"


def chat(weechat: WeeChat, helper: FakeHelper) -> None:
    """Send, receive, refuse, and leave text in the input line."""
    weechat.use(helper)
    weechat.command("/logger set 9")
    weechat.command("/set logger.level.python.chut 9")
    weechat.command("/set logger.file.flush_delay 0")
    weechat.type(SENT)
    weechat.type(f"/me {SENT}")
    weechat.type(f"/usr/{SENT}")
    helper.wait_for_command(type="send_chat", id=2, text=f"/me {SENT}")
    helper.emit("chat_status", id=2, status="refused", reason="no")
    helper.emit("chat", seq=1, text=RECEIVED, late=False)
    weechat.wait_for(RECEIVED)
    weechat.command("/input history_previous", CHUT)
    weechat.command("/input delete_line", CHUT)
    weechat.command(f"/input insert {LEFT}", CHUT)
    weechat.command("/print known words", "irc.server.t")


def test_files_after_quit(weechat: WeeChat, helper: FakeHelper) -> None:
    """Neither in logs nor anywhere else."""
    chat(weechat, helper)
    weechat.quit()
    assert weechat.files_with("known words")
    assert not weechat.files_with("Zurbagan")


def test_files_after_saving_for_an_upgrade(weechat: WeeChat, helper: FakeHelper) -> None:
    """The file contains the text and the history of all other buffers."""
    chat(weechat, helper)
    weechat.type("/print known command", "irc.server.t")
    weechat.command("/upgrade -save")
    (upgrade,) = weechat.home.rglob("weechat.upgrade")
    assert b"known words" in upgrade.read_bytes()
    assert b"/print known command" in upgrade.read_bytes()
    assert not weechat.files_with("Zurbagan")


# Everything that /input can do with the text in the line, except deleting and moving in it.
ACTIONS = [
    "split_return",
    "send Zurbagan sent",
    "complete_next",
    "search_text",
    "search_text_here",
    "search_history",
    "search_switch_where",
    "search_stop",
    "search_stop_here",
    "history_previous",
    "history_next",
    "history_global_previous",
    "history_global_next",
    "history_use_get_next",
    "delete_line",
    "undo",
    "insert \\n",
    "grab_key",
    "return",
]


@pytest.mark.parametrize("action", ACTIONS)
def test_no_key_puts_text_in_a_history(weechat: WeeChat, helper: FakeHelper, action: str) -> None:
    """WeeChat keeps an unfinished text as well when the user goes back."""
    weechat.use(helper)
    weechat.type("/print known command", "irc.server.t")
    for text in ["Zurbagan one", "Zurbagan two\nZurbagan three"]:
        weechat.command("/input delete_line", CHUT)
        weechat.command(f"/input insert {text}", CHUT)
        weechat.command(f"/input {action}", CHUT)
        weechat.command("/input history_previous", CHUT)
    weechat.command("/upgrade -save")
    assert weechat.files_with("known command")
    assert not weechat.files_with("Zurbagan")


def test_user_removes_the_variable(weechat: WeeChat, helper: FakeHelper) -> None:
    """There is no way to log chat, not even by mistake."""
    chat(weechat, helper)
    weechat.command("/buffer set localvar_del_no_log 1", CHUT)
    weechat.command("/logger set 9", CHUT)
    weechat.type(SENT)
    helper.emit("chat", seq=2, text=f"{RECEIVED}\n{RECEIVED} later", late=False)
    weechat.wait_for(f"{RECEIVED} later")
    helper.emit("session", state="active", epoch=1, chat_paused=False)
    weechat.wait_for("The session is active")
    weechat.quit()
    assert weechat.files_with("The session is active")
    assert not weechat.files_with("Zurbagan")


def test_upgrade(weechat: WeeChat, helper: FakeHelper) -> None:
    """The buffer is there again, without the old chat."""
    chat(weechat, helper)
    weechat.upgrade()
    helper.hello(starts=2)
    helper.emit("session", state="active", epoch=1, chat_paused=False)
    weechat.wait_for("The session is active")
    assert not weechat.shown("Zurbagan")
    weechat.type("still works")
    wait_until(lambda: helper.sent("send_chat")[-1]["text"] == "still works", "the new message")
    weechat.quit()
    assert not weechat.files_with("Zurbagan")


def test_buffer_is_not_logged_from_the_first_line(
    tmp_path: Path, server: IrcServer, helper: FakeHelper
) -> None:
    """Not even an empty log exists, also if logging was set up before."""
    with WeeChat(tmp_path / "me", server) as weechat:
        chat(weechat, helper)
        weechat.quit()
        logs = [path.name for path in (weechat.home / "logs").iterdir()]
    assert logs
    assert not [name for name in logs if "chut" in name]
