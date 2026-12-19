"""One local action per manual or scheduled invocation."""

import json
import os
import sys

from . import evaluator, execute
from .cycle import cycle

if __name__ == "__main__":
    path, action, *args = sys.argv[1:]
    if args and (
        args != ["--scheduled"]
        or os.getenv("AETHYME_M1_SCHEDULE") != "1"
        or action not in ("observe", "compare")
    ):
        sys.exit("scheduled operation disabled")
    if action == "cycle":
        print(json.dumps(cycle(path, json.load(sys.stdin)), allow_nan=False))
        sys.exit(0)
    if action == "criteria":
        print(evaluator())
    else:
        print(
            json.dumps(
                execute(path, action, {} if action == "history" else json.load(sys.stdin)),
                sort_keys=True,
                allow_nan=False,
            )
        )
