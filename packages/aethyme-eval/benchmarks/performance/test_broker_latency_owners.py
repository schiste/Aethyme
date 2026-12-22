"""Controls for synthetic quarantined ownership history."""
import hashlib
import sqlite3
import tempfile
import unittest
from pathlib import Path

from broker_latency import fixture_path
from broker_latency_owners import (seed_quarantined_resource_leases,
                                   validate_quarantined_resource_lease_count)


class QuarantinedOwnerFixtureTests(unittest.TestCase):
    def test_count_is_bounded_and_zero_does_not_open_a_fixture(self):
        for count in (0, 1, 26, 64):
            self.assertEqual(validate_quarantined_resource_lease_count(count), count)
        for count in (-1, 65, True, 1.5, '2'):
            with self.subTest(count=count), self.assertRaises(ValueError):
                validate_quarantined_resource_lease_count(count)
        self.assertFalse(seed_quarantined_resource_leases(None, None, 0, None)['enabled'])

    def test_seed_requires_bootstrap_and_adds_only_fixture_quarantine(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            repo = root / 'repo'
            repo.mkdir()
            (root / 'host-state').mkdir()
            database = root / 'host-state' / 'host-resources.db'
            repository = hashlib.sha256(b'github.com/playground/latency').hexdigest()
            with sqlite3.connect(database) as connection:
                connection.executescript(
                    'PRAGMA foreign_keys=ON;'
                    'CREATE TABLE meta (key TEXT PRIMARY KEY,value INTEGER);'
                    "INSERT INTO meta VALUES ('schema_version',2),('generation',1);"
                    'CREATE TABLE resource_leases ('
                    'lease_id TEXT PRIMARY KEY,request_id TEXT,request_digest TEXT,'
                    'repository TEXT,worktree_fingerprint TEXT,run_id TEXT,'
                    'generation INTEGER,ownership_token TEXT,state TEXT,holder_pid INTEGER,'
                    'created_at INTEGER,expires_at INTEGER,updated_at INTEGER,released_at INTEGER);'
                    'CREATE TABLE resource_allocations ('
                    'lease_id TEXT REFERENCES resource_leases(lease_id),resource_key TEXT,'
                    'kind TEXT,value TEXT,units INTEGER,capacity_limit INTEGER);')
                with self.assertRaisesRegex(RuntimeError, 'bootstrap is missing'):
                    seed_quarantined_resource_leases(root, repo, 2, fixture_path)
                connection.execute(
                    'INSERT INTO resource_leases '
                    '(lease_id,repository,worktree_fingerprint,generation,state) '
                    'VALUES (?,?,?,?,?)',
                    ('bootstrap', repository, 'a' * 64, 1, 'released'))
            result = seed_quarantined_resource_leases(root, repo, 2, fixture_path)
            self.assertEqual(result['quarantined_resource_leases'], 2)
            self.assertNotIn('ownership_token', result)
            with sqlite3.connect(database) as connection:
                rows = connection.execute(
                    "SELECT repository,worktree_fingerprint,state,holder_pid,released_at "
                    "FROM resource_leases WHERE state='quarantined'").fetchall()
                self.assertEqual(len(rows), 2)
                self.assertTrue(all(row == (repository,
                                            result['unmatched_owner_fingerprint'],
                                            'quarantined', None, None) for row in rows))
                self.assertEqual(connection.execute(
                    'SELECT COUNT(*) FROM resource_allocations').fetchone()[0], 2)
                self.assertEqual(connection.execute(
                    "SELECT value FROM meta WHERE key='generation'").fetchone()[0], 3)
                self.assertEqual(connection.execute('PRAGMA foreign_key_check').fetchall(), [])


if __name__ == '__main__':
    unittest.main()
