"""Run only on pre-recorded Playground results."""

import json
import sys
from pathlib import Path

from .paired import compare

if __name__ == "__main__":
    split, freeze, left, right = sys.argv[1:]
    print(
        json.dumps(
            compare(
                Path(freeze).read_bytes(),
                json.loads(Path(left).read_bytes()),
                json.loads(Path(right).read_bytes()),
                split,
            ),
            sort_keys=True,
            allow_nan=False,
        )
    )
