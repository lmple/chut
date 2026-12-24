"""What the user enters, and what becomes of it (WEE-11 to WEE-14)."""

import pytest

import chut

DIGITS = "0123456789abcdef" * 4


@pytest.mark.parametrize(
    "text", ["hello", " /quit", "a\n/quit", "/me waves", "/me a\nb", "\x02bold\x02"]
)
def test_chat_is_sent_as_entered(text: str) -> None:
    """Nothing is cut off or added, and an action is chat."""
    assert chut.read_input(text) == chut.Chat(text)


def test_two_slashes_send_one() -> None:
    """The only way to send text that starts with a slash."""
    assert chut.read_input("//usr/bin") == chut.Chat("/usr/bin")


@pytest.mark.parametrize("text", ["/quit", "/strat", "/chut pin x", "/buffer 1", "/me"])
def test_commands_are_left_to_weechat(text: str) -> None:
    """Also mistyped ones: they are never chat."""
    assert chut.read_input(text) == chut.Entered.COMMAND


@pytest.mark.parametrize(
    "text", ["/", "/ x", "/usr/bin/env", "/* note */", "/quit\nsecret", "/quit x\nsecret", "/é"]
)
def test_unclear_text_is_refused(text: str) -> None:
    """WeeChat would take it for text, and put it in its history."""
    assert chut.read_input(text) == chut.Entered.UNCLEAR


def test_empty_input() -> None:
    """Enter alone does nothing."""
    assert chut.read_input("") == chut.Entered.NOTHING


def test_action_text() -> None:
    """Only with the space, and only at the start."""
    assert chut.action_of("/me waves") == "waves"
    assert chut.action_of("/mean") is None
    assert chut.action_of("x /me waves") is None


@pytest.mark.parametrize(
    ("arguments", "expected"),
    [
        ("", chut.Request("status")),
        ("  ", chut.Request("status")),
        ("peer libera Bob", chut.Request("peer", ("libera", "Bob"))),
        (f"pin {DIGITS}", chut.Request("pin", (DIGITS,))),
        (f"pin -replace {DIGITS}", chut.Request("replace", (DIGITS,))),
        ("start", chut.Request("start")),
        ("rekey", chut.Request("rekey")),
        ("restart", chut.Request("restart")),
        ("guard on", chut.Request("guard on")),
        ("guard  off", chut.Request("guard off")),
    ],
)
def test_commands(arguments: str, expected: chut.Request) -> None:
    """Every form in the help text."""
    assert chut.read_command(arguments) == expected


@pytest.mark.parametrize(
    "arguments",
    [
        "help",
        "peer",
        "peer libera",
        "peer libera #chan",
        "peer libera a,b",
        "peer libera Bob x",
        "pin",
        "pin -replace",
        "pin abc",
        "pin -replace abc",
        f"pin {DIGITS}0",
        f"pin {DIGITS.upper()}",
        f"pin {DIGITS} -replace",
        f"pin -force {DIGITS}",
        "start now",
        "rekey now",
        "guard",
        "guard of",
    ],
)
def test_unclear_commands_do_nothing(arguments: str) -> None:
    """A guess could delete a session."""
    with pytest.raises(chut.UsageError):
        chut.read_command(arguments)


def test_history_goes_back_and_forth() -> None:
    """Like WeeChat's own, with the unfinished text at the end."""
    recall = chut.Recall().add("one").add("two")
    recall, text = recall.older("draft")
    assert text == "two"
    recall, text = recall.older(text)
    assert text == "one"
    recall, text = recall.older(text)
    assert text == "one"
    recall, text = recall.newer(text)
    assert text == "two"
    recall, text = recall.newer(text)
    assert text == "draft"
    recall, text = recall.newer(text)
    assert text == "draft"


def test_history_limits_and_repeats() -> None:
    """The newest 100, and the same text only once in a row."""
    recall = chut.Recall()
    for number in range(150):
        recall = recall.add(str(number)).add(str(number))
    assert recall.entries == tuple(str(number) for number in range(50, 150))
    recall, _ = recall.older("")
    assert recall.add("new").older("")[1] == "new"
    assert chut.Recall().older("draft") == (chut.Recall(), "draft")


def test_message_waits_and_is_sent() -> None:
    """The title names what the oldest one waits for."""
    messages, first = chut.Messages().enter()
    messages, second = messages.enter()
    assert first != second
    assert messages.waiting == 2
    messages = messages.queued(second, "lines before it").queued(first, "IRC is not connected")
    assert messages.summary(away=False) == "2 waiting: IRC is not connected"
    assert messages.summary(away=True) == "2 waiting: your peer is offline"
    messages = messages.finished(first)
    assert messages.summary(away=False) == "1 waiting: lines before it"
    assert messages.open == (second,)


def test_summary_without_a_reason() -> None:
    """The helper has not answered yet, or nothing waits."""
    messages, _ = chut.Messages().enter()
    assert messages.summary(away=False) == "1 waiting"
    assert chut.Messages().summary(away=True) == ""


def test_unknown_message() -> None:
    """The helper answers only for what it was given, and only once."""
    messages, first = chut.Messages().enter()
    done = messages.finished(first)
    with pytest.raises(chut.BadOutputError):
        done.finished(first)
    with pytest.raises(chut.BadOutputError):
        messages.queued(7, "why")


def test_helper_ends() -> None:
    """Nothing is open afterwards, and no number is used again."""
    messages, first = chut.Messages().enter()
    messages, second = messages.enter()
    assert messages.open == (first, second)
    messages, third = messages.lost().enter()
    assert messages.open == (third,)
    assert third not in {first, second}


@pytest.mark.parametrize(
    ("seconds", "expected"),
    [
        (-5, "less than a minute"),
        (59, "less than a minute"),
        (60, "1 minute"),
        (3599, "59 minutes"),
        (3600, "1 hour"),
        (47 * 3600, "47 hours"),
        (3 * 86400 + 5, "3 days"),
    ],
)
def test_age(seconds: int, expected: str) -> None:
    """Clocks of two people differ, so an age below zero is normal."""
    assert chut.age(1000, 1000 + seconds) == expected
