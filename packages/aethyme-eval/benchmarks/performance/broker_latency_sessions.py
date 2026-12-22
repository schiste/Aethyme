"""Seed removed-session history in a disposable broker latency Playground."""
import os
import sqlite3
import time

MAX_CLEANED_SESSION_HISTORY = 20_000


def validate_cleaned_session_history_count(value):
    if (isinstance(value, bool) or not isinstance(value, int)
            or value < 0 or value > MAX_CLEANED_SESSION_HISTORY):
        raise ValueError(
            f'cleaned session history count must be between 0 and '
            f'{MAX_CLEANED_SESSION_HISTORY}')
    return value


def seed_cleaned_session_history(root, repo, count, fixture_path, present_paths=0):
    """Add terminal rows; optionally retain synthetic checkout contents."""
    count = validate_cleaned_session_history_count(count)
    if (isinstance(present_paths, bool) or not isinstance(present_paths, int)
            or present_paths < 0 or present_paths > count):
        raise ValueError('present cleaned paths must be between 0 and cleaned sessions')
    if count == 0:
        return {'enabled': False, 'cleaned_sessions': 0,
                'present_cleaned_paths': 0}
    root = fixture_path(root, root, 'fixture root', must_exist=True)
    repo = fixture_path(repo, root, 'Playground repository', must_exist=True)
    worktrees = fixture_path(root / 'worktrees', root, 'fixture worktrees', must_exist=True)
    if any(os.path.lexists(worktrees / f'synthetic-removed-{index:05d}')
           for index in range(count)):
        raise RuntimeError('a synthetic removed-session path already exists')
    database = fixture_path(repo / '.aethyme' / 'broker.db', root,
                            'fixture broker database', must_exist=True)
    if not database.is_file():
        raise RuntimeError('fixture broker database is not a regular file')
    connection = sqlite3.connect(database.as_uri() + '?mode=rw', uri=True,
                                 timeout=10, isolation_level=None)
    try:
        connection.execute('PRAGMA foreign_keys = ON')
        connection.execute('BEGIN IMMEDIATE')
        required = {'worktree_path', 'branch', 'origin', 'status', 'task', 'diff_base',
                    'created_at', 'updated_at', 'last_activity_at', 'cleanup_state',
                    'closed_at', 'cleanup_completed_at'}
        columns = {row[1] for row in connection.execute('PRAGMA table_info(sessions)')}
        if not required <= columns:
            raise RuntimeError('fixture broker schema is missing session columns')
        active = connection.execute(
            "SELECT COUNT(*) FROM sessions WHERE cleanup_state='open'").fetchone()[0]
        existing = connection.execute(
            "SELECT COUNT(*) FROM sessions WHERE branch LIKE 'agent/synthetic-cleaned-%'").fetchone()[0]
        if active == 0 or existing:
            raise RuntimeError('fixture sessions are missing or synthetic history already exists')
        before = connection.execute('SELECT COUNT(*) FROM sessions').fetchone()[0]
        now_ms = int(time.time() * 1000)
        connection.executemany(
            'INSERT INTO sessions '
            '(worktree_path,branch,origin,status,task,diff_base,created_at,'
            'updated_at,last_activity_at,cleanup_state,closed_at,cleanup_completed_at) '
            'VALUES (?,?,?,?,?,?,?,?,?,?,?,?)',
            ((str(worktrees / f'synthetic-removed-{index:05d}'),
              f'agent/synthetic-cleaned-{index:05d}', 'spawned', 'cleaned',
              'synthetic removed Playground session', None,
              now_ms - 86_400_000, now_ms - 86_400_000, now_ms - 86_400_000,
              'cleaned', now_ms - 86_400_000, now_ms - 86_400_000)
             for index in range(count)))
        after = connection.execute('SELECT COUNT(*) FROM sessions').fetchone()[0]
        if after - before != count:
            raise RuntimeError('seeded session count does not match the request')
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
    for index in range(present_paths):
        checkout = worktrees / f'synthetic-removed-{index:05d}'
        checkout.mkdir()
        for file_index in range(66):
            (checkout / f'fixture-file-{file_index:03d}').write_text('synthetic\n')
        for directory_index in range(33):
            (checkout / f'fixture-dir-{directory_index:03d}').mkdir()
    return {'enabled': True, 'database_relative_path': '.aethyme/broker.db',
            'cleaned_sessions': count, 'sessions_before_seed': before,
            'sessions_after_seed': after,
            'present_cleaned_paths': present_paths,
            'retained_worktrees_added': present_paths,
            'top_level_entries_per_retained_path': 99,
            'seed_method': 'fixture-only SQLite transaction with synthetic checkout contents'}
