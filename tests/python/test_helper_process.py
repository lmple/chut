"""The helper starts, stops and fails (WEE-3, WEE-4, WEE-18, WEE-19)."""

import json
import os
import re
import signal
import time
from pathlib import Path

import pytest
from fake_helper import FakeHelper
from irc_server import IrcServer
from waiting import wait_until
from weechat_driver import ROOT, WeeChat

FRAME = "chut1:0123456789abcdef:1:2:QUJD"
HELLO = '{"type":"hello","v":1}\n'
ENDED = "The helper has stopped"


def test_nothing_runs_without_a_peer(weechat: WeeChat) -> None:
    """The status says what to do."""
    assert weechat.children() == []
    weechat.command("/chut")
    weechat.wait_for("/chut peer <server> <nick>")
    weechat.command("/chut restart")
    assert weechat.children() == []


def test_first_commands(weechat: WeeChat, helper: FakeHelper) -> None:
    """The helper refuses anything before hello."""
    weechat.use(helper)
    helper.wait_for_command(type="status")
    assert helper.commands == [
        {"type": "hello", "v": 1},
        {"type": "irc_state", "connected": True, "target": "peer", "prefix_len": None},
        {"type": "status"},
    ]


def test_settings_reach_the_helper(weechat: WeeChat, helper: FakeHelper) -> None:
    """Empty ones are left to the helper."""
    weechat.use(helper)
    arguments = helper.state / "arguments"
    assert arguments.read_text().split("\n") == ["helper", "--state-dir", str(helper.state)]
    weechat.command("/set plugins.var.python.chut.burst 1")
    weechat.command("/set plugins.var.python.chut.interval 5")
    helper.wait_for_command(type="status")
    helper.commands.clear()
    weechat.command("/chut restart")
    helper.hello(starts=2)
    helper.wait_for_command(type="status")
    assert [command["type"] for command in helper.commands] == ["hello", "irc_state", "status"]
    options = ["--burst", "1", "--interval", "5"]
    assert arguments.read_text().split("\n")[3:] == options


def test_no_identity(weechat: WeeChat) -> None:
    """The first thing a new user meets."""
    weechat.command("/chut peer t peer")
    weechat.wait_for("chut init")
    weechat.wait_for(ENDED)
    assert not weechat.state.exists()


def test_missing_program(weechat: WeeChat) -> None:
    """The second thing."""
    weechat.command("/set plugins.var.python.chut.helper /nowhere/chut")
    weechat.command("/chut peer t peer")
    weechat.wait_for("/nowhere/chut")
    weechat.wait_for("plugins.var.python.chut.helper")
    assert weechat.children() == []


@pytest.mark.parametrize("end", ["quit", "unload", "upgrade"])
def test_clean_end(weechat: WeeChat, end: str) -> None:
    """The real helper notices if it was not stopped cleanly."""
    fingerprint = re.search("[0-9a-f]{64}", weechat.chut("init"))
    assert fingerprint
    weechat.command("/chut peer t peer")
    wait_until(lambda: _shows_fingerprint(weechat, fingerprint.group()), "the fingerprint")
    if end == "quit":
        weechat.quit()
    elif end == "unload":
        weechat.command("/python unload chut")
        assert weechat.children() == []
    else:
        weechat.upgrade()
        wait_until(weechat.children, "the helper after the upgrade")
        wait_until(lambda: _shows_fingerprint(weechat, fingerprint.group()), "the fingerprint")
        assert not weechat.shown("not stopped cleanly")
        weechat.quit()
    output = weechat.chut("helper", text=HELLO)
    assert "hello" in output
    assert "unclean_stop" not in output


def _shows_fingerprint(weechat: WeeChat, fingerprint: str) -> int:
    weechat.command("/chut")
    return weechat.shown(fingerprint)


def test_helper_runs_again_with_weechat(weechat: WeeChat, helper: FakeHelper) -> None:
    """The peer and the settings are saved."""
    weechat.use(helper)
    weechat.quit()
    wait_until(lambda: helper.stopped, "the end of the helper")
    weechat.start()
    helper.hello(starts=2)


def test_killed_helper_stays_off(weechat: WeeChat) -> None:
    """Only the user starts it again, and then learns what happened."""
    fingerprint = weechat.chut("init").split()[-1]
    weechat.command("/chut peer t peer")
    wait_until(lambda: _shows_fingerprint(weechat, fingerprint), "the fingerprint")
    (child,) = weechat.children()
    os.kill(child, signal.SIGKILL)
    weechat.wait_for(ENDED)
    weechat.wait_for("/chut restart")
    time.sleep(0.5)
    assert weechat.children() == []
    weechat.command("/chut restart")
    weechat.wait_for("not stopped cleanly")
    assert len(weechat.children()) == 1


def test_fatal_error(weechat: WeeChat, helper: FakeHelper) -> None:
    """Its message is shown, and nothing starts by itself."""
    weechat.use(helper)
    helper.emit("error", code="save_failed", message="the disk is full", fatal=True)
    helper.end()
    weechat.wait_for("the disk is full")
    weechat.wait_for(ENDED)
    assert weechat.children() == []
    assert helper.starts == 1


@pytest.mark.parametrize(
    "output",
    [
        b"secret words" * 100000,
        b"secret words\n",
        b'{"type":"gap","count":"secret words"}\n',
        b'{"type":"hello","v":2,"fingerprint":"secret words"}\n',
        b"[" * 60000 + b"\n",
    ],
    ids=["no line break", "no JSON", "wrong field", "wrong version", "nested"],
)
def test_wrong_output_ends_the_helper(weechat: WeeChat, helper: FakeHelper, output: bytes) -> None:
    """Nobody knows what such a program would do next."""
    weechat.use(helper)
    helper.raw(output)
    weechat.wait_for(ENDED)
    assert weechat.children() == []
    assert not weechat.shown("secret")
    assert not weechat.files_with("secret words")


def test_split_events(weechat: WeeChat, helper: FakeHelper) -> None:
    """Cut inside a character, and two in one piece."""
    weechat.use(helper)
    events = [
        f'{{"type":"error","code":"refused","message":"dé{name}","fatal":false}}\n'
        for name in ["jà", "jeuner"]
    ]
    data = "".join(events).encode()
    cut = data.index("é".encode()) + 1
    helper.raw(data[:cut])
    time.sleep(0.05)
    helper.raw(data[cut:])
    weechat.wait_for("déjeuner")
    assert weechat.shown("déjà") == 1


def test_unknown_event(weechat: WeeChat, helper: FakeHelper) -> None:
    """It is reported, and the next one is handled."""
    weechat.use(helper)
    helper.emit("news", text="secret words")
    helper.emit("error", code="refused", message="the next one", fatal=False)
    weechat.wait_for("the next one")
    assert weechat.shown("unknown") == 1
    assert not weechat.shown("secret")


def test_helper_that_does_not_read(weechat: WeeChat, helper: FakeHelper, server: IrcServer) -> None:
    """WeeChat goes on, and gives up on the helper at the limit."""
    helper.be_deaf()
    weechat.command(f"/set plugins.var.python.chut.helper {helper.program}")
    weechat.command(f"/set plugins.var.python.chut.state_dir {helper.state}")
    weechat.command("/chut peer t peer")
    wait_until(lambda: helper.starts, "the helper")
    line = FRAME + "A" * 350
    for _ in range(500):
        server.say("peer", "me", line)
    weechat.command("/print still here")
    weechat.wait_for("still here", "core.weechat")
    assert len(weechat.children()) == 1
    for _ in range(3000):
        server.say("peer", "me", line)
    weechat.wait_for(ENDED)
    assert weechat.children() == []


def test_helper_that_reads_late(weechat: WeeChat, helper: FakeHelper, server: IrcServer) -> None:
    """Every command arrives, in order, and WeeChat rests afterwards."""
    helper.be_deaf()
    weechat.command(f"/set plugins.var.python.chut.helper {helper.program}")
    weechat.command(f"/set plugins.var.python.chut.state_dir {helper.state}")
    weechat.command("/chut peer t peer")
    wait_until(lambda: helper.starts, "the helper")
    texts = [f"chut1:{number}:" + "A" * 350 for number in range(1000)]
    for text in texts:
        server.say("peer", "me", text)
    server.say("peer", "me", "ordinary")
    weechat.wait_for("ordinary", "irc.t.peer")
    helper.listen()
    wait_until(lambda: len(helper.sent("irc_line")) == 1000, "all lines")
    assert [line["text"] for line in helper.sent("irc_line")] == texts
    before = _processor_seconds(weechat)
    time.sleep(0.5)
    assert _processor_seconds(weechat) - before < 0.2


def _processor_seconds(weechat: WeeChat) -> float:
    fields = Path(f"/proc/{weechat.process.pid}/stat").read_text().rpartition(")")[2].split()
    return (int(fields[11]) + int(fields[12])) / os.sysconf("SC_CLK_TCK")


def test_helper_that_stops_reading(weechat: WeeChat, helper: FakeHelper, server: IrcServer) -> None:
    """Commands would vanish. What it has written before is still shown."""
    weechat.use(helper)
    helper.close_input()
    wait_until(lambda: not (helper.state / "closed").exists(), "the closed input")
    server.say("peer", "me", FRAME)
    weechat.wait_for(ENDED)
    assert weechat.children() == []


def test_helper_that_stops_reading_late(
    weechat: WeeChat, helper: FakeHelper, server: IrcServer
) -> None:
    """The same if commands were still waiting to be read."""
    helper.be_deaf()
    weechat.command(f"/set plugins.var.python.chut.helper {helper.program}")
    weechat.command(f"/set plugins.var.python.chut.state_dir {helper.state}")
    weechat.command("/chut peer t peer")
    wait_until(lambda: helper.starts, "the helper")
    for _ in range(1000):
        server.say("peer", "me", FRAME + "A" * 350)
    server.say("peer", "me", "ordinary")
    weechat.wait_for("ordinary", "irc.t.peer")
    helper.close_input()
    helper.listen()
    weechat.wait_for(ENDED)
    assert weechat.children() == []
    assert not weechat.shown("Internal error")


def test_helper_that_does_not_stop(weechat: WeeChat, helper: FakeHelper) -> None:
    """It is killed after 2 seconds, so that WeeChat can quit."""
    helper.be_deaf()
    weechat.command(f"/set plugins.var.python.chut.helper {helper.program}")
    weechat.command(f"/set plugins.var.python.chut.state_dir {helper.state}")
    weechat.command("/chut peer t peer")
    wait_until(lambda: helper.starts, "the helper")
    start = time.monotonic()
    weechat.quit()
    assert 1.5 < time.monotonic() - start < 6
    wait_until(lambda: helper.stopped, "the end of the helper")


def test_last_words(weechat: WeeChat, helper: FakeHelper) -> None:
    """What the helper still writes when it is stopped is not lost."""
    (helper.state / "farewell").write_text(
        '{"type":"error","code":"refused","message":"good bye","fatal":false}\n'
    )
    weechat.use(helper)
    weechat.command("/chut restart")
    helper.hello(starts=2)
    weechat.wait_for("good bye")


def test_upgrade_that_only_saves(weechat: WeeChat, helper: FakeHelper) -> None:
    """The helper is stopped, as if it were real, and then runs again."""
    weechat.use(helper)
    weechat.command("/upgrade -save")
    helper.hello(starts=2)
    weechat.command("/chut")
    weechat.wait_for("Helper: running")
    weechat.command("/upgrade -save")
    weechat.command("/chut restart")
    helper.hello(starts=3)
    time.sleep(1.2)
    assert helper.starts == 3
    assert len(weechat.children()) == 1


def test_helper_survives_the_terminal(weechat: WeeChat, helper: FakeHelper) -> None:
    """Closing it ends everything in WeeChat's session, before the helper has stopped."""
    weechat.use(helper)
    (child,) = weechat.children()
    assert os.getsid(child) != os.getsid(weechat.process.pid)


def test_event_that_cannot_be_shown(tmp_path: Path, server: IrcServer, helper: FakeHelper) -> None:
    """The next one in the same piece is shown."""
    script = (ROOT / "chut.py").read_text()
    start = (
        'def safe(text: str) -> str:\n    """Make text from outside safe to show in one line."""\n'
    )
    assert start in script
    broken = script.replace(start, f'{start}    if "secret" in text: raise ValueError(text)\n')
    with WeeChat(tmp_path / "me", server, script=broken) as weechat:
        weechat.use(helper)
        events = [
            {"type": "error", "code": "refused", "message": message, "fatal": False}
            for message in ["secret words", "the next one"]
        ]
        helper.raw("".join(json.dumps(event) + "\n" for event in events).encode())
        weechat.wait_for("the next one")
        assert weechat.shown("Internal error: ValueError in line") == 1
        assert len(weechat.children()) == 1
        weechat.quit()
        assert not weechat.files_with("secret words")


def _callbacks() -> list[str]:
    return re.findall(r"@callback\(.*\)\ndef (\w+)", (ROOT / "chut.py").read_text())


def test_all_callbacks_are_found() -> None:
    """Every function that WeeChat calls by name has the wrapper.

    Except the last check of the guard, whose answer is a line. test_guard.py forces its errors.
    """
    script = (ROOT / "chut.py").read_text()
    named = set(re.findall(r'"(on_\w+)"', script))
    assert named
    assert named - set(_callbacks()) == {"on_outgoing"}


@pytest.mark.parametrize(
    "name", _callbacks() if "@callback" in (ROOT / "chut.py").read_text() else []
)
def test_error_in_a_callback(
    tmp_path: Path, server: IrcServer, helper: FakeHelper, name: str
) -> None:
    """It is reported without content, and WeeChat goes on."""
    script = (ROOT / "chut.py").read_text()
    broken, count = re.subn(
        rf'(def {name}\([^)]*\) -> int:\n    """[^"]*"""\n)',
        r'\1    if _script.server: raise ValueError(f"secret words {FORMATS}")\n',
        script,
    )
    assert count == 1
    with WeeChat(tmp_path / "me", server, script=broken) as weechat:
        weechat.command(f"/set plugins.var.python.chut.helper {helper.program}")
        weechat.command(f"/set plugins.var.python.chut.state_dir {helper.state}")
        weechat.command("/chut peer t peer")
        wait_until(lambda: helper.starts, "the helper")
        server.say("peer", "me", FRAME)
        server.say("peer", "me", "ordinary")
        weechat.wait_for("ordinary", "irc.t.peer")
        weechat.command("/chut")
        assert not weechat.shown("chut1:", "irc.t.peer")
        weechat.quit()
        assert not weechat.files_with("secret words")
        assert not weechat.files_with("Traceback")
