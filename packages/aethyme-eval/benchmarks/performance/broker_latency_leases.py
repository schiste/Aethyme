"""Seed active path leases only in a disposable broker latency Playground."""
import sqlite3
import time

MAX_ACTIVE_PATH_LEASES = 12_000
BOOTSTRAP_PATH = 'performance/active-lease-bootstrap'


def validate_active_path_lease_count(value):
    if (isinstance(value, bool) or not isinstance(value, int)
            or value < 0 or value > MAX_ACTIVE_PATH_LEASES):
        raise ValueError(f'active path lease count must be between 0 and {MAX_ACTIVE_PATH_LEASES}')
    return value


def seed_active_path_leases(binary, command, root, repo, worktree, session_ids,
                            count, fixture_path):
    """Use a real claim as a schema witness, then seed only the isolated database."""
    count = validate_active_path_lease_count(count)
    if count == 0:
        return {'enabled': False, 'active_path_leases': 0}
    root = fixture_path(root, root, 'fixture root', must_exist=True)
    repo = fixture_path(repo, root, 'Playground repository', must_exist=True)
    worktree = fixture_path(worktree, root, 'broker worktree', must_exist=True)
    ids = tuple(session_ids)
    if not ids or any(isinstance(value, bool) or not isinstance(value, int) or value <= 0
                      for value in ids) or len(set(ids)) != len(ids):
        raise RuntimeError('active lease workload requires distinct fixture session ids')
    command([str(binary), 'broker', 'advanced', 'leases', 'claim', BOOTSTRAP_PATH,
             '--session', str(ids[0]), '--json'], worktree, label='active_path_lease_bootstrap')
    database = fixture_path(repo / '.aethyme' / 'broker.db', root,
                            'fixture broker database', must_exist=True)
    if not database.is_file():
        raise RuntimeError('fixture broker database is not a regular file')
    connection = sqlite3.connect(database.as_uri() + '?mode=rw', uri=True,
                                 timeout=10, isolation_level=None)
    try:
        connection.execute('PRAGMA foreign_keys = ON')
        connection.execute('BEGIN IMMEDIATE')
        for table, required in {
                'sessions': {'id', 'cleanup_state'},
                'leases': {'session_id', 'path', 'kind', 'created_at',
                           'expires_at', 'released_at'}}.items():
            columns = {row[1] for row in connection.execute(f'PRAGMA table_info({table})')}
            if not required <= columns:
                raise RuntimeError(f'fixture broker schema is missing columns from {table}')
        placeholders = ','.join('?' for _ in ids)
        owned = dict(connection.execute(
            f'SELECT id,cleanup_state FROM sessions WHERE id IN ({placeholders})', ids))
        if set(owned) != set(ids) or set(owned.values()) != {'open'}:
            raise RuntimeError('active lease workload has non-open or foreign sessions')
        bootstrap = connection.execute(
            'SELECT kind FROM leases WHERE session_id=? AND path=? AND released_at IS NULL',
            (ids[0], BOOTSTRAP_PATH)).fetchall()
        if bootstrap != [('explicit',)]:
            raise RuntimeError('public bootstrap did not create one active explicit lease')
        now_ms = int(time.time() * 1000)
        active_sql = ('SELECT COUNT(*) FROM leases WHERE released_at IS NULL '
                      'AND (expires_at IS NULL OR expires_at > ?)')
        before = connection.execute(active_sql, (now_ms,)).fetchone()[0]
        if before > count:
            raise RuntimeError('fixture already has more active leases than requested')
        connection.executemany(
            'INSERT INTO leases (session_id,path,kind,created_at,expires_at,released_at) '
            'VALUES (?,?,?,?,NULL,NULL)',
            ((ids[index % len(ids)],
              f'packages/aethyme-eval/benchmarks/performance/fixture/src/typescript/'
              f'src/active-lease-{index:05d}.ts', 'implicit', now_ms - index)
             for index in range(before, count)))
        observed = connection.execute(active_sql, (now_ms,)).fetchone()[0]
        if observed != count:
            raise RuntimeError('seeded path lease count does not match the request')
        kinds = dict(connection.execute(
            'SELECT kind,COUNT(*) FROM leases WHERE released_at IS NULL '
            'AND (expires_at IS NULL OR expires_at > ?) GROUP BY kind', (now_ms,)))
        if connection.execute('PRAGMA foreign_key_check').fetchall():
            raise RuntimeError('seeded broker database has foreign-key violations')
        if connection.execute('PRAGMA quick_check').fetchone() != ('ok',):
            raise RuntimeError('seeded broker database failed SQLite quick_check')
        connection.commit()
    except Exception:
        connection.rollback()
        raise
    finally:
        connection.close()
    return {'enabled': True, 'database_relative_path': '.aethyme/broker.db',
            'active_path_leases': observed, 'before_seed': before,
            'public_explicit_claims': 1, 'transactionally_seeded': count - before,
            'kinds': kinds, 'session_count': len(ids),
            'seed_method': 'public claim, then fixture-only SQLite transaction'}
