import sqlite3
import tempfile
import unittest
from pathlib import Path

from broker_latency import fixture_path
from broker_latency_leases import (BOOTSTRAP_PATH, MAX_ACTIVE_PATH_LEASES,
                                   seed_active_path_leases,
                                   validate_active_path_lease_count)


class ActivePathLeaseTests(unittest.TestCase):
    def test_count_is_bounded_and_zero_does_not_open_a_fixture(self):
        for count in (0, 1, 10_716, MAX_ACTIVE_PATH_LEASES):
            self.assertEqual(validate_active_path_lease_count(count), count)
        for count in (-1, True, 1.5, '7', MAX_ACTIVE_PATH_LEASES + 1):
            with self.subTest(count=count), self.assertRaises(ValueError):
                validate_active_path_lease_count(count)
        self.assertFalse(seed_active_path_leases(None, None, None, None, None,
                                                 None, 0, None)['enabled'])

    def test_seed_uses_only_open_fixture_sessions_and_preserves_integrity(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            repo, worktree = root / 'repo', root / 'worktree'
            (repo / '.aethyme').mkdir(parents=True)
            worktree.mkdir()
            database = repo / '.aethyme' / 'broker.db'
            with sqlite3.connect(database) as connection:
                connection.executescript(
                    'CREATE TABLE sessions (id INTEGER PRIMARY KEY, cleanup_state TEXT NOT NULL);'
                    'CREATE TABLE leases (id INTEGER PRIMARY KEY, session_id INTEGER NOT NULL '
                    'REFERENCES sessions(id), path TEXT NOT NULL, kind TEXT NOT NULL, '
                    'created_at INTEGER NOT NULL, expires_at INTEGER, released_at INTEGER);'
                    "INSERT INTO sessions VALUES (1,'open'),(2,'open'),(3,'open');"
                    "INSERT INTO leases (session_id,path,kind,created_at) "
                    f"VALUES (1,'{BOOTSTRAP_PATH}','explicit',1);"
                )
            calls = []
            result = seed_active_path_leases(
                '/fixture/aethyme', lambda *args, **kwargs: calls.append((args, kwargs)),
                root, repo, worktree, (1, 2, 3), 17, fixture_path)
            self.assertEqual(result['active_path_leases'], 17)
            self.assertEqual(result['transactionally_seeded'], 16)
            self.assertEqual(result['kinds'], {'explicit': 1, 'implicit': 16})
            self.assertEqual(len(calls), 1)
            self.assertEqual(calls[0][0][0][3:6], ['leases', 'claim', BOOTSTRAP_PATH])
            with sqlite3.connect(database) as connection:
                self.assertEqual(connection.execute('SELECT COUNT(*) FROM leases').fetchone()[0], 17)
                self.assertEqual(connection.execute('PRAGMA quick_check').fetchone(), ('ok',))

    def test_schema_refusal_leaves_rows_unchanged(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            repo, worktree = root / 'repo', root / 'worktree'
            (repo / '.aethyme').mkdir(parents=True)
            worktree.mkdir()
            database = repo / '.aethyme' / 'broker.db'
            with sqlite3.connect(database) as connection:
                connection.executescript(
                    'CREATE TABLE sessions (id INTEGER PRIMARY KEY, cleanup_state TEXT NOT NULL);'
                    'CREATE TABLE leases (id INTEGER PRIMARY KEY, session_id INTEGER NOT NULL, '
                    'path TEXT NOT NULL, created_at INTEGER NOT NULL, released_at INTEGER);'
                    "INSERT INTO sessions VALUES (1,'open');"
                    f"INSERT INTO leases (session_id,path,created_at) VALUES (1,'{BOOTSTRAP_PATH}',1);"
                )
            with self.assertRaisesRegex(RuntimeError, 'missing columns from leases'):
                seed_active_path_leases(
                    '/fixture/aethyme', lambda *args, **kwargs: None,
                    root, repo, worktree, (1,), 2, fixture_path)
            with sqlite3.connect(database) as connection:
                self.assertEqual(connection.execute('SELECT COUNT(*) FROM leases').fetchone()[0], 1)


if __name__ == '__main__':
    unittest.main()
