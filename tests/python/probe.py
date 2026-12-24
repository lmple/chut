"""Runs inside WeeChat, and does there what a test asks for."""

import json
import os
import socket
from typing import Any

import weechat as w

_connection: socket.socket
_received = b""


def _find(name: str) -> str:
    plugin, _, rest = name.partition(".")
    return w.buffer_search(plugin, rest)


def _infolist(name: str, pointer: str, fields: list[str]) -> list[dict[str, str]]:
    infolist = w.infolist_get(name, pointer, "")
    rows = []
    while w.infolist_next(infolist):
        rows.append({field: w.infolist_string(infolist, field) for field in fields})
    w.infolist_free(infolist)
    return rows


def _answer(request: dict[str, Any]) -> Any:  # noqa: ANN401
    match request:
        case {"do": "command", "buffer": name, "text": text}:
            return w.command(_find(name), text)
        case {"do": "type", "buffer": name, "text": text}:
            # Like a user: go there, write, press Enter.
            buffer = _find(name)
            w.buffer_set(buffer, "display", "1")
            w.buffer_set(buffer, "input", text)
            w.command(buffer, "/input return")
            return w.buffer_get_string(buffer, "input")
        case {"do": "lines", "buffer": name}:
            buffer = _find(name)
            rows = (
                _infolist("buffer_lines", buffer, ["prefix", "message", "tags"]) if buffer else []
            )
            plain = [{key: w.string_remove_color(row[key], "") for key in row} for row in rows]
            return [{**row, "raw": raw["message"]} for row, raw in zip(plain, rows, strict=True)]
        case {"do": "buffers"}:
            return [row["full_name"] for row in _infolist("buffer", "", ["full_name"])]
        case {"do": "get", "buffer": name, "property": key}:
            return w.buffer_get_string(_find(name), key)
        case _:
            raise ValueError("unknown request")


def on_request(_data: str, _fd: int) -> int:
    """Answer everything that has arrived."""
    global _received
    _received += _connection.recv(65536)
    *lines, _received = _received.split(b"\n")
    for line in lines:
        answer = json.dumps(_answer(json.loads(line)))
        _connection.sendall(answer.encode() + b"\n")
    return w.WEECHAT_RC_OK


if __name__ == "__main__":
    w.register("probe", "chut", "1", "", "Lets a test drive this WeeChat", "", "")
    _connection = socket.create_connection(("127.0.0.1", int(os.environ["PROBE_PORT"])))
    w.hook_fd(_connection.fileno(), 1, 0, 0, "on_request", "")
