"""Text from outside is made safe before it is shown (WEE-9, WEE-10)."""

import random
import sys
import unicodedata

import pytest

import chut

FORMATS = "\x02\x03\x04\x0f\x16\x1d\x1e\x1f"
DIRECTIONS = [0x061C, 0x200E, 0x200F, *range(0x202A, 0x202F), *range(0x2066, 0x206A)]
CONTROLS = [code for code in range(sys.maxunicode + 1) if unicodedata.category(chr(code)) == "Cc"]


def test_every_control_character_is_visible_outside_chat() -> None:
    """Only a tab has another form than its code."""
    assert len(CONTROLS) == 65
    for code in CONTROLS:
        expected = "    " if chr(code) == "\t" else f"<U+{code:04X}>"
        assert chut.safe(f"a{chr(code)}b") == f"a{expected}b"


@pytest.mark.parametrize("code", DIRECTIONS)
def test_direction_characters_are_visible(code: int) -> None:
    """They could make a text read differently from what it says."""
    assert chut.safe(f"a{chr(code)}b") == f"a<U+{code:04X}>b"
    assert chut.chat_lines(f"a{chr(code)}b") == [f"a<U+{code:04X}>b"]


def test_chat_keeps_only_formats_and_line_breaks() -> None:
    """Every other control character is as visible in chat as elsewhere."""
    for code in CONTROLS:
        character = chr(code)
        if character == "\n":
            continue
        expected = character if character in FORMATS else chut.safe(character)
        assert chut.chat_lines(f"a{character}b") == [f"a{expected}b"]


def test_line_breaks_split_chat() -> None:
    """Empty lines stay, and the line ends of Windows are line ends."""
    assert chut.chat_lines("one\n\ntwo\r\nthree") == ["one", "", "two", "three"]
    assert chut.chat_lines("one\rtwo") == ["one<U+000D>two"]


def test_forged_line_stays_one_part_of_the_message() -> None:
    """A tab is what separates nick and text in WeeChat."""
    assert chut.chat_lines("hi\nme\tI said this") == ["hi", "me    I said this"]


@pytest.mark.parametrize(
    "text",
    [
        "déjà vu",
        chr(0x5E9) + chr(0x5DC) + chr(0x5D5) + chr(0x5DD),
        chr(0x1F469) + chr(0x200D) + chr(0x1F4BB),
        "<U+001B>",
    ],
)
def test_letters_are_unchanged(text: str) -> None:
    """Accents, Hebrew and joined emoji are not control characters."""
    assert chut.safe(text) == text
    assert chut.chat_lines(text) == [text]


def test_half_of_a_character_is_visible() -> None:
    """JSON can express it, but WeeChat could not print it."""
    assert chut.safe(chr(0xD800)) == "<U+D800>"


def test_random_text_is_always_safe() -> None:
    """The result can be printed, and shows nothing twice when it is made safe again."""
    source = random.Random(1)
    pool = [*CONTROLS, *DIRECTIONS, *range(0x20, 0x7F), 0xD800, 0xE9, 0x1F600]
    for _ in range(2000):
        text = "".join(chr(code) for code in source.choices(pool, k=30))
        shown = chut.safe(text)
        shown.encode()
        assert chut.safe(shown) == shown
        for line in chut.chat_lines(text):
            line.encode()
            hidden = {character for character in line if unicodedata.category(character) == "Cc"}
            assert hidden <= set(FORMATS)
