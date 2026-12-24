"""Frames, nicks, outgoing lines and presence (WEE-1, WEE-2, WEE-5 to WEE-7, WEE-15)."""

import random

import pytest

import chut

FRAME = "chut1:0123456789abcdef:1:2:QUJD"
GUARDED = frozenset({"peer", "peer{1}"})


def test_frame_to_send() -> None:
    """Exactly what the helper makes."""
    assert chut.is_sendable(FRAME)
    assert chut.is_sendable("chut1:0123456789abcde-:64:64:" + "_" * 300)


@pytest.mark.parametrize(
    "text",
    [
        "",
        "hello",
        " " + FRAME,
        FRAME + "\n",
        FRAME + "\r\nPRIVMSG x :y",
        FRAME + " secret",
        FRAME + "é",
        FRAME.replace("chut1", "chut2"),
        "chut1:0123456789abcdef:1:2:",
        "chut1:0123456789abcde:1:2:QUJD",
        "chut1:0123456789abcdef:1:2:" + "A" * 500,
    ],
)
def test_nothing_else_is_sent(text: str) -> None:
    """The helper is trusted with keys, but a bug must not send chat."""
    assert not chut.is_sendable(text)


@pytest.mark.parametrize(
    ("text", "expected"),
    [
        (FRAME, True),
        ("chut1:", True),
        ("chut27:from the future", True),
        ("chut1 is nice", False),
        ("chut: hello", False),
        ("see chut1:", False),
        ("", False),
    ],
)
def test_received_frames(text: str, expected: bool) -> None:
    """Damaged frames and those of other versions are for the helper to report."""
    assert chut.is_frame(text) is expected


def test_nicks_are_compared_like_servers_do() -> None:
    """Brackets are the capitals of braces there, and only ASCII has capitals."""
    assert chut.fold("Peer[1]\\~") == chut.fold("pEER{1}|^")
    assert chut.fold("É") != chut.fold("é")


@pytest.mark.parametrize("nick", ["peer", "Peer[1]", "_x-", "é", "`a|b"])
def test_possible_nicks(nick: str) -> None:
    """Newer servers allow more than ASCII."""
    assert chut.is_nick(nick)


@pytest.mark.parametrize(
    "nick",
    [
        "",
        "a b",
        "a,b",
        "#chan",
        "&x",
        "a!b",
        "a@b",
        ":a",
        "@a",
        "+a",
        "$a",
        "a.b",
        "a*",
        "a?",
        "a\tb",
    ],
)
def test_impossible_nicks(nick: str) -> None:
    """They would mean a channel, a list or a mask."""
    assert not chut.is_nick(nick)


@pytest.mark.parametrize(
    "line",
    [
        "PRIVMSG peer :secret",
        "PRIVMSG PEER :secret",
        "PRIVMSG Peer[1] :secret",
        "privmsg peer secret",
        "NOTICE peer :secret",
        "PRIVMSG other,peer :secret",
        "PRIVMSG peer,other :secret",
        "PRIVMSG peer!u@h :secret",
        "PRIVMSG peer@server :secret",
        "PRIVMSG peer%host :secret",
        "PRIVMSG @peer :secret",
        "PRIVMSG :peer",
        "PRIVMSG  peer  :secret",
        " PRIVMSG peer :secret",
        "@+x=1 PRIVMSG peer :secret",
        "@a;b=c  :x!y@z PRIVMSG peer :secret",
        ":x PRIVMSG peer :secret",
        "PRIVMSG peer :\x01ACTION secret\x01",
        "PRIVMSG peer :" + FRAME,
    ],
)
def test_guard_stops_lines_to_the_peer(line: str) -> None:
    """Every form that a server would deliver to the peer."""
    assert chut.must_stop(line, GUARDED, None)


@pytest.mark.parametrize(
    "line",
    [
        "",
        "PRIVMSG",
        "PRIVMSG ",
        "PRIVMSG :",
        "PRIVMSG , :secret",
        "@tags",
        ":prefix",
        "JOIN #chan",
        "PRIVMSG other :x\nPRIVMSG peer :secret",
        "PRIVMSG other :x\rPRIVMSG peer :secret",
        "PRIVMSG\tpeer :secret",
    ],
)
def test_guard_stops_what_it_cannot_read(line: str) -> None:
    """It is asked only about messages, so anything else is not understood."""
    assert chut.must_stop(line, GUARDED, None)


@pytest.mark.parametrize(
    "line",
    [
        "PRIVMSG other :peer",
        "PRIVMSG #peer :hello peer",
        "PRIVMSG @#peer :hello",
        "PRIVMSG other,#chan :hello",
        "PRIVMSG peer2 :hello",
        "NOTICE other :hello",
        "@+x=1 PRIVMSG other :PRIVMSG peer",
        "  PRIVMSG  other  :hello",
        "@a;b=c  :x!y@z  privmsg other hello",
    ],
)
def test_guard_leaves_others_alone(line: str) -> None:
    """Channels and other nicks are not affected."""
    assert not chut.must_stop(line, GUARDED, None)


@pytest.mark.parametrize("command", ["CPRIVMSG", "cnotice"])
def test_guard_knows_the_other_commands(command: str) -> None:
    """Some servers have them for operators of a channel."""
    assert chut.must_stop(f"{command} peer #chan :hello", GUARDED, None)
    assert not chut.must_stop(f"{command} other #chan :hello", GUARDED, None)


@pytest.mark.parametrize(
    ("text", "server", "targets"),
    [
        ("/msg Peer hello", "t", ["peer"]),
        ("/msg  a,Peer  hello", "t", ["a", "peer"]),
        ("/msg * hello", "t", ["here"]),
        ("/msg -server u @peer!x@y hello", "u", ["peer"]),
        ("/msg", "t", []),
        ("/msg -server", "t", []),
        ("/msg -server u", "u", []),
        ("/query peer", "t", []),
        ("/query -noswitch -server u peer,x hello", "u", ["peer", "x"]),
        ("/query peer hello", "t", ["peer"]),
        ("/notice -server u peer hello", "u", ["peer"]),
        ("/ctcp * version", "t", ["here"]),
        ("/dcc chat peer", "t", ["peer"]),
        ("/dcc send peer /tmp/x", "t", ["peer"]),
        ("/dcc list", "t", []),
        ("/me waves", "t", ["here"]),
        ("/say hello", "t", ["here"]),
        ("/quote PRIVMSG peer :hello", "t", ["peer"]),
        ("/quote -server u @a=b :x privmsg #c,peer :hello", "u", ["#c", "peer"]),
        ("/quote WHOIS peer", "t", []),
        ("/quote \rNOTICE peer :hello", "t", ["peer"]),
        ("/quote JOIN #c\rPRIVMSG peer :hello", "t", ["peer"]),
        ("/whois peer", "t", []),
        ("/message peer hello", "t", []),
    ],
)
def test_targets_of_commands(text: str, server: str, targets: list[str]) -> None:
    """Whom a command writes to, and on which server."""
    assert chut.command_targets(text, "t", "here") == (server, targets)


def test_guard_lets_only_the_line_being_sent_pass() -> None:
    """A frame is no reason by itself: only the script sends frames."""
    line = f"PRIVMSG peer :{FRAME}"
    assert not chut.must_stop(line, GUARDED, line)
    assert chut.must_stop(line + "x", GUARDED, line)
    assert chut.must_stop("PRIVMSG peer :secret", GUARDED, line)


def test_guard_without_a_peer() -> None:
    """Without a peer chut does not touch any line."""
    assert not chut.must_stop("PRIVMSG peer :hello", frozenset(), None)
    assert not chut.must_stop("nonsense", frozenset(), None)


def test_random_lines_to_the_peer_are_stopped() -> None:
    """Whatever stands around the target."""
    source = random.Random(2)
    for _ in range(2000):
        targets = source.sample(["a", "#b", "@#c", "d!e@f", ""], k=source.randint(0, 4))
        targets.insert(
            source.randint(0, len(targets)), source.choice(["peer", "PEER!x@y", "Peer{1]"])
        )
        start = source.choice(["", "@t=1 ", ":me!u@h ", "@t=1 :me "])
        command = source.choice(["PRIVMSG", "notice", "PrivMsg"])
        line = f"{start}{command} {','.join(targets)} :text"
        assert chut.must_stop(line, GUARDED, None), line


def online() -> chut.Peer:
    """Return a peer on a connected server, of whom nothing else is known."""
    return chut.Peer.saved_as("Peer").server_connected()


def test_presence_unknown_counts_as_online() -> None:
    """Without news nothing would ever be sent."""
    assert not chut.Peer.saved_as("Peer").reachable
    assert online().reachable
    assert not online().server_disconnected().reachable


def test_peer_leaves_and_returns() -> None:
    """As WeeChat reports it for the saved nick."""
    away = online().went_offline()
    assert not away.reachable
    assert away.away
    assert away.came_online().reachable


def test_peer_is_heard_before_the_news() -> None:
    """Without MONITOR the news can be a minute late."""
    heard = online().went_offline().heard_from()
    assert heard.reachable
    assert not heard.is_gone("peer").reachable
    assert not heard.went_offline().reachable


def test_no_such_nick_alone_does_not_pause() -> None:
    """WeeChat would never report a return, because it saw nobody leave."""
    assert online().is_gone("Peer").reachable


def test_connecting_again_forgets_the_old_news() -> None:
    """WeeChat asks again after connecting."""
    again = online().went_offline().server_disconnected().server_connected()
    assert again.reachable


def test_nick_change_is_followed() -> None:
    """The saved nick stays, and both names are guarded."""
    peer = online().renamed("pEER", "Peer_away")
    assert (peer.saved, peer.nick) == ("Peer", "Peer_away")
    assert peer.is_peer("peer_AWAY")
    assert not peer.is_peer("peer")
    assert peer.guarded == {"peer", "peer_away"}
    assert online().renamed("other", "x") == online()


def test_followed_nick_ignores_news_of_the_saved_one() -> None:
    """The server reports the saved nick as gone, because it is."""
    peer = online().renamed("peer", "new").went_offline()
    assert peer.nick == "new"
    assert peer.reachable


def test_followed_nick_ends() -> None:
    """Then only what WeeChat knows about the saved nick counts."""
    peer = online().renamed("peer", "new")
    ended = peer.went_offline().is_gone("NEW")
    assert ended.nick == "Peer"
    assert not ended.reachable
    assert ended.guarded == {"peer", "new"}
    assert peer.is_gone("other") == peer


def test_saved_nick_comes_back() -> None:
    """Also if the end of the followed nick was not seen."""
    peer = online().renamed("peer", "new").went_offline().came_online()
    assert peer.nick == "Peer"
    assert peer.reachable


def test_change_back_ends_following() -> None:
    """It is the saved nick again, and there."""
    peer = online().renamed("peer", "new").went_offline().renamed("new", "PEER")
    assert peer.nick == "Peer"
    assert peer.reachable


def test_following_has_a_limit() -> None:
    """A server could otherwise fill the memory with names."""
    peer = online()
    for number in range(100):
        assert not peer.gave_up
        peer = peer.renamed(peer.nick, f"n{number}")
        assert peer.nick == f"n{number}"
    peer = peer.renamed("n99", "n100")
    assert peer.gave_up
    assert peer.nick == "Peer"
    assert len(peer.guarded) == 101
    assert peer.renamed("Peer", "again").nick == "Peer"


def test_giving_up_forgets_the_followed_nick() -> None:
    """Frames of a nick that is no longer followed say nothing about the saved one."""
    peer = online().went_offline()
    for number in range(100):
        peer = peer.renamed(peer.nick, f"n{number}")
    assert not peer.heard_from().renamed("n99", "n100").reachable


@pytest.mark.parametrize("nick", ["#chan", "a,b", "", "a b"])
def test_impossible_new_nick(nick: str) -> None:
    """A server could otherwise direct the lines elsewhere."""
    peer = online().renamed("peer", nick)
    assert peer.nick == "Peer"
    assert peer.guarded == {"peer"}
