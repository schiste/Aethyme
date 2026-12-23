import os
import unittest
from pathlib import Path


class AnswerFile(unittest.TestCase):
    def test_answer(self):
        result = Path(os.environ["EVAL_WORKSPACE"]) / "result.txt"
        self.assertEqual(result.read_text().strip(), "42")
