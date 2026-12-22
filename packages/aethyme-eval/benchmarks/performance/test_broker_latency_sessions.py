import sqlite3
import tempfile
import unittest
from pathlib import Path

from broker_latency import fixture_path
from broker_latency_sessions import (MAX_CLEANED_SESSION_HISTORY,
                                     seed_cleaned_session_history,
                                     validate_cleaned_session_history_count)


class CleanedSessionHistoryTests(unittest.TestCase):
    def test_count_is_bounded_and_zero_does_not_open_a_fixture(self):
        for count in (0, 1, 18_574, MAX_CLEANED_SESSION_HISTORY):
            self.assertEqual(validate_cleaned_session_history_count(count), count)
        for count in (-1, True, 1.5, '7', MAX_CLEANED_SESSION_HISTORY + 1):
            with self.subTest(count=count), self.assertRaises(ValueError):
                validate_cleaned_session_history_count(count)
        self.assertFalse(seed_cleaned_session_history(None, None, 0, None)['enabled'])
        for present in (-1, True, 1, 1.5):
            with self.subTest(present=present), self.assertRaises(ValueError):
                seed_cleaned_session_history(None, None, 0, None, present)

    def test_seed_adds_only_removed_fixture_sessions(self):
        for present in (0, 2):
            with self.subTest(present=present), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary).resolve()
                repo = root / 'repo'
                (repo / '.aethyme').mkdir(parents=True)
                (root / 'worktrees').mkdir()
                database = repo / '.aethyme' / 'broker.db'
                with sqlite3.connect(database) as connection:
                    connection.executescript(
                        'CREATE TABLE sessions (id INTEGER PRIMARY KEY, worktree_path TEXT, '
                        'branch TEXT, origin TEXT, status TEXT, task TEXT, diff_base TEXT, '
                        'created_at INTEGER, updated_at INTEGER, last_activity_at INTEGER, '
                        'cleanup_state TEXT, closed_at INTEGER, cleanup_completed_at INTEGER);'
                        "INSERT INTO sessions (worktree_path,branch,cleanup_state) "
                        "VALUES ('/fixture/live','agent/live','open');")
                result = seed_cleaned_session_history(
                    root, repo, 17, fixture_path, present)
                self.assertEqual(result['cleaned_sessions'], 17)
                self.assertEqual(result['sessions_before_seed'], 1)
                self.assertEqual(result['sessions_after_seed'], 18)
                self.assertEqual(result['present_cleaned_paths'], present)
                with sqlite3.connect(database) as connection:
                    rows = connection.execute(
                        "SELECT worktree_path,cleanup_state,status FROM sessions "
                        "WHERE branch LIKE 'agent/synthetic-cleaned-%' ORDER BY id").fetchall()
                    self.assertEqual(len(rows), 17)
                    self.assertTrue(all(state == status == 'cleaned'
                                        for _, state, status in rows))
                    self.assertTrue(all(Path(path).is_relative_to(root / 'worktrees')
                                        and Path(path).exists() == (index < present)
                                        for index, (path, _, _) in enumerate(rows)))
                    for path, _, _ in rows[:present]:
                        self.assertEqual(len(list(Path(path).iterdir())), 99)
                    self.assertEqual(connection.execute('PRAGMA quick_check').fetchone(), ('ok',))

    def test_schema_refusal_leaves_rows_unchanged(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            repo = root / 'repo'
            (repo / '.aethyme').mkdir(parents=True)
            (root / 'worktrees').mkdir()
            database = repo / '.aethyme' / 'broker.db'
            with sqlite3.connect(database) as connection:
                connection.execute('CREATE TABLE sessions (id INTEGER PRIMARY KEY)')
                connection.execute('INSERT INTO sessions VALUES (1)')
            with self.assertRaisesRegex(RuntimeError, 'missing session columns'):
                seed_cleaned_session_history(root, repo, 2, fixture_path)
            with sqlite3.connect(database) as connection:
                self.assertEqual(connection.execute('SELECT COUNT(*) FROM sessions').fetchone()[0], 1)

    def test_existing_checkout_path_is_not_described_as_removed(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            repo = root / 'repo'
            (repo / '.aethyme').mkdir(parents=True)
            worktrees = root / 'worktrees'
            worktrees.mkdir()
            (worktrees / 'synthetic-removed-00000').mkdir()
            with self.assertRaisesRegex(RuntimeError, 'path already exists'):
                seed_cleaned_session_history(root, repo, 1, fixture_path)


if __name__ == '__main__':
    unittest.main()
