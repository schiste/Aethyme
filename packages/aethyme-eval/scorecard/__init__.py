"""Local search scorecard: Explore, document search and knowledge briefs.

Run as ``python3 -B -m scorecard`` from ``packages/aethyme-eval``; see README.md.
"""

import sys
from pathlib import Path

# The package's own statistics (``aethyme_eval.stats``) are reused from ``src``.
sys.path.append(str(Path(__file__).resolve().parent.parent / "src"))
