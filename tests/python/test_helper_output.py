"""Reading what the helper writes (WEE-19)."""

import json

import pytest

import chut


def test_cut_at_every_position() -> None:
    """Also inside a character of several bytes."""
    whole = '{"text":"é😀"}\n{"b":1}\n'.encode()
    for cut in range(len(whole) + 1):
        first, rest = chut.split_lines(b"", whole[:cut])
        second, rest = chut.split_lines(rest, whole[cut:])
        assert [*first, *second] == ['{"text":"é😀"}'.encode(), b'{"b":1}']
        assert rest == b""


def test_line_limit() -> None:
    """As long as the helper's own limit, and not one byte longer."""
    longest = b"x" * 65536
    assert chut.split_lines(b"", longest + b"\n") == ([longest], b"")
    assert chut.split_lines(longest, b"") == ([], longest)
    for pending, data in [(longest, b"x"), (b"", longest + b"x\n"), (b"x", longest + b"\n")]:
        with pytest.raises(chut.BadOutputError):
            chut.split_lines(pending, data)


EVENTS = [
    '{"type":"hello","v":1,"fingerprint":"ab"}',
    '{"type":"hello","v":1,"fingerprint":"ab","role":"A"}',
    '{"type":"pinned","fingerprint":"ab","role":"B"}',
    '{"type":"offer","fingerprint":"ab","created":5}',
    '{"type":"session","state":"none","epoch":null,"chat_paused":false}',
    '{"type":"session","state":"active","epoch":3,"chat_paused":true}',
    '{"type":"updated","epoch":3}',
    '{"type":"chat","seq":1,"text":"hi","late":false}',
    '{"type":"gap","count":2}',
    '{"type":"chat_status","id":1,"status":"sent","reason":null}',
    '{"type":"chat_status","id":1,"status":"queued","reason":"why"}',
    '{"type":"send_line","text":"chut1:"}',
    '{"type":"error","code":"refused","message":"no","fatal":false}',
]


@pytest.mark.parametrize("line", EVENTS)
def test_events_of_the_helper(line: str) -> None:
    """Every event that API-4 names."""
    event = chut.read_event(line.encode())
    assert event == json.loads(line)


@pytest.mark.parametrize("line", EVENTS)
def test_missing_or_mistyped_fields(line: str) -> None:
    """No later code has to check a field again."""
    whole = json.loads(line)
    for name in whole:
        without = {key: value for key, value in whole.items() if key != name}
        optional = (whole["type"], name) == ("hello", "role")
        for changed in [{**whole, name: [whole[name]]}, *([] if optional else [without])]:
            with pytest.raises(chut.BadOutputError):
                chut.read_event(json.dumps(changed).encode())


@pytest.mark.parametrize(
    "line",
    [
        b"",
        b"secret",
        b'"secret"',
        b"[]",
        b'{"type":1}',
        b'{"type":"gap","count":true}',
        b'{"type":"gap","count":"2"}',
        b'{"type":"chat","seq":1,"text":"secret","late":0}',
        b'{"type":"chat_status","id":1,"status":"secret","reason":null}',
        b'{"type":"pinned","fingerprint":"ab","role":"secret"}',
        b'{"type":"session","state":"secret","epoch":1,"chat_paused":false}',
        b'{"type":"session","state":["none"],"epoch":1,"chat_paused":false}',
        b'{"type":"gap","count":' + b"9" * 5000 + b"}",
        b"[" * 60000,
        b'"\xff secret"',
    ],
)
def test_errors_do_not_repeat_the_line(line: bytes) -> None:
    """It could contain chat."""
    with pytest.raises(chut.BadOutputError) as caught:
        chut.read_event(line)
    assert "secret" not in str(caught.value)
    assert caught.value.__suppress_context__


def test_unknown_event_is_named() -> None:
    """It comes from a newer helper, and is reported and ignored."""
    assert chut.read_event(b'{"type":"news","x":1}') == {"type": "unknown"}
