"""Waiting for something that another program does."""

import time
from collections.abc import Callable

LIMIT = 15.0


def wait_until(condition: Callable[[], object], what: str, limit: float | None = None) -> None:
    """Wait until the condition holds, and fail with `what` after the limit in seconds."""
    deadline = time.monotonic() + (limit or LIMIT)
    while not condition():
        if time.monotonic() > deadline:
            raise AssertionError(f"waited in vain for: {what}")
        time.sleep(0.01)
