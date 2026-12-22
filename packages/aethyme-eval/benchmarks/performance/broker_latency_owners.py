"""Exercise quarantined host-resource ownership in an isolated Playground."""
import hashlib
import sqlite3
import time


MAX_QUARANTINED_RESOURCE_LEASES = 64


def validate_quarantined_resource_lease_count(value):
    if (isinstance(value, bool) or not isinstance(value, int)
            or value < 0 or value > MAX_QUARANTINED_RESOURCE_LEASES):
        raise ValueError(
            f'quarantined resource lease count must be between 0 and '
            f'{MAX_QUARANTINED_RESOURCE_LEASES}')
    return value


def seed_quarantined_resource_leases(root, repo, count, fixture_path):
    """Add unmatched owners after the public acquire/release bootstrap."""
    count = validate_quarantined_resource_lease_count(count)
    if count == 0:
        return {'enabled': False, 'quarantined_resource_leases': 0}
    root = fixture_path(root, root, 'fixture root', must_exist=True)
    fixture_path(repo, root, 'Playground repository', must_exist=True)
    database = fixture_path(root / 'host-state' / 'host-resources.db', root,
                            'fixture host-resource database', must_exist=True)
    if not database.is_file():
        raise RuntimeError('fixture host-resource database is not a regular file')
    repository = hashlib.sha256(b'github.com/playground/latency').hexdigest()
    unmatched_owner = hashlib.sha256(b'fixture/unmatched-worktree').hexdigest()
    connection = sqlite3.connect(database.as_uri() + '?mode=rw', uri=True,
                                 timeout=10, isolation_level=None)
    try:
        connection.execute('PRAGMA foreign_keys = ON')
        connection.execute('BEGIN IMMEDIATE')
        schema = connection.execute(
            "SELECT value FROM meta WHERE key='schema_version'").fetchone()
        if schema != (2,):
            raise RuntimeError('unsupported fixture host-resource schema')
        bootstrap = connection.execute(
            "SELECT COUNT(*) FROM resource_leases WHERE repository=? AND state='released'",
            (repository,)).fetchone()[0]
        if bootstrap < 1:
            raise RuntimeError('fixture host-resource bootstrap is missing')
        prior = connection.execute(
            "SELECT COUNT(*) FROM resource_leases WHERE state='quarantined'").fetchone()[0]
        if prior:
            raise RuntimeError('fixture already contains quarantined resource leases')
        generation = connection.execute(
            "SELECT value FROM meta WHERE key='generation'").fetchone()[0]
        if generation != connection.execute(
                'SELECT MAX(generation) FROM resource_leases').fetchone()[0]:
            raise RuntimeError('fixture resource generation is inconsistent')
        old_ms = int(time.time() * 1000) - 86_400_000
        connection.executemany(
            'INSERT INTO resource_leases '
            '(lease_id,request_id,request_digest,repository,worktree_fingerprint,run_id,'
            'generation,ownership_token,state,holder_pid,created_at,expires_at,updated_at,released_at) '
            'VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?)',
            ((f'fixture-quarantine-{index:03d}', f'fixture-quarantine-{index:03d}',
              hashlib.sha256(f'fixture-request-{index}'.encode()).hexdigest(),
              repository, unmatched_owner, f'fixture-quarantine-{index:03d}',
              generation + index + 1,
              hashlib.sha256(f'fixture-token-{index}'.encode()).hexdigest(),
              'quarantined', None, old_ms, old_ms + 3600_000,
              old_ms + 3600_001, None)
             for index in range(count)))
        connection.executemany(
            'INSERT INTO resource_allocations '
            '(lease_id,resource_key,kind,value,units,capacity_limit) '
            'VALUES (?,?,?,?,?,?)',
            ((f'fixture-quarantine-{index:03d}', 'fixture-owner-capacity',
              'capacity', f'fixture-owner-pool-{index:03d}', 1, 1)
             for index in range(count)))
        connection.execute("UPDATE meta SET value=? WHERE key='generation'",
                           (generation + count,))
        if connection.execute('PRAGMA foreign_key_check').fetchall():
            raise RuntimeError('fixture host-resource foreign-key check failed')
        if connection.execute('PRAGMA quick_check').fetchone() != ('ok',):
            raise RuntimeError('fixture host-resource quick check failed')
        connection.commit()
    except Exception:
        connection.rollback()
        raise
    finally:
        connection.close()
    return {'enabled': True, 'quarantined_resource_leases': count,
            'unmatched_owner_fingerprint': unmatched_owner,
            'fixture_repository_sha256': repository,
            'seed_method': 'fixture-only SQLite transaction after public bootstrap'}
