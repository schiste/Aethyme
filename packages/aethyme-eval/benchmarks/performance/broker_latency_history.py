"""Seed bounded event and settled-operation history in a disposable Playground."""
import json
import sqlite3
import time


MAX_EVENT_HISTORY = 5_000_000
MAX_OPERATION_HISTORY = 350_000
EVENT_KINDS = (
    'lease.released', 'lease.released', 'lease.released', 'lease.released',
    'broker.command.succeeded', 'broker.command.succeeded',
    'broker.command.succeeded', 'lease.overlap', 'lease.overlap',
    'operation.prepared', 'operation.running', 'operation.succeeded',
    'session.holder_bound', 'broker.command.failed', 'pr_watch.polled',
    'lease.claimed',
)
EVENT_PAYLOAD = json.dumps({'fixture': 'x' * 220}, separators=(',', ':'))
OPERATION_COMMAND = json.dumps(['fixture', 'x' * 98], separators=(',', ':'))
OPERATION_DETAILS = json.dumps({'fixture': 'x' * 926}, separators=(',', ':'))


def validate_history_count(value, upper, label):
    if (isinstance(value, bool) or not isinstance(value, int)
            or value < 0 or value > upper):
        raise ValueError(f'{label} must be between 0 and {upper}')
    return value


def _fixture_database(root, repo, fixture_path, table, required_columns):
    root = fixture_path(root, root, 'fixture root', must_exist=True)
    repo = fixture_path(repo, root, 'Playground repository', must_exist=True)
    database = fixture_path(repo / '.aethyme' / 'broker.db', root,
                            'fixture broker database', must_exist=True)
    if not database.is_file():
        raise RuntimeError('fixture broker database is not a regular file')
    connection = sqlite3.connect(database.as_uri() + '?mode=rw', uri=True,
                                 timeout=10, isolation_level=None)
    try:
        connection.execute('PRAGMA foreign_keys = ON')
        columns = {row[1] for row in connection.execute(f'PRAGMA table_info({table})')}
        if not required_columns <= columns:
            raise RuntimeError(f'fixture broker schema is missing {table} columns')
        session_ids = [row[0] for row in
                       connection.execute('SELECT id FROM sessions ORDER BY id')]
        if not session_ids:
            raise RuntimeError('fixture broker has no sessions')
        return connection, session_ids
    except Exception:
        connection.close()
        raise


def seed_event_history(root, repo, count, fixture_path):
    """Append old, deterministic events without copying production payloads."""
    count = validate_history_count(count, MAX_EVENT_HISTORY, 'event history count')
    if count == 0:
        return {'enabled': False, 'events_added': 0}
    connection, session_ids = _fixture_database(
        root, repo, fixture_path, 'events',
        {'id', 'schema_version', 'ts', 'kind', 'session_id', 'payload_json'})
    try:
        before = connection.execute('SELECT COUNT(*) FROM events').fetchone()[0]
        old_ms = int(time.time() * 1000) - 86_400_000
        connection.execute('BEGIN IMMEDIATE')
        for start in range(0, count, 10_000):
            connection.executemany(
                'INSERT INTO events (schema_version,ts,kind,session_id,payload_json) '
                'VALUES (?,?,?,?,?)',
                ((1, old_ms, EVENT_KINDS[index % len(EVENT_KINDS)],
                  session_ids[index % len(session_ids)], EVENT_PAYLOAD)
                 for index in range(start, min(start + 10_000, count))))
        after = connection.execute('SELECT COUNT(*) FROM events').fetchone()[0]
        if after - before != count:
            raise RuntimeError('seeded event count does not match the request')
        if connection.execute('PRAGMA quick_check').fetchone() != ('ok',):
            raise RuntimeError('seeded broker database failed SQLite quick_check')
        connection.commit()
    except Exception:
        connection.rollback()
        raise
    finally:
        connection.close()
    return {'enabled': True, 'events_added': count, 'events_before_seed': before,
            'events_after_seed': after, 'kind_pattern': list(EVENT_KINDS),
            'payload_bytes': len(EVENT_PAYLOAD),
            'seed_method': 'fixture-only SQLite transaction with old synthetic events'}


def seed_operation_history(root, repo, count, fixture_path):
    """Append settled writes; status must not invent pending operations."""
    count = validate_history_count(
        count, MAX_OPERATION_HISTORY, 'operation history count')
    if count == 0:
        return {'enabled': False, 'operations_added': 0}
    connection, session_ids = _fixture_database(
        root, repo, fixture_path, 'coordinated_operations',
        {'id', 'session_id', 'provider', 'repository', 'scope', 'effect',
         'authorization_reason', 'status', 'command_json', 'pid',
         'exit_code', 'details_json', 'created_at', 'updated_at', 'finished_at'})
    try:
        before = connection.execute(
            'SELECT COUNT(*) FROM coordinated_operations').fetchone()[0]
        old_ms = int(time.time() * 1000) - 86_400_000
        connection.execute('BEGIN IMMEDIATE')
        for start in range(0, count, 10_000):
            connection.executemany(
                'INSERT INTO coordinated_operations '
                '(session_id,provider,repository,scope,effect,authorization_reason,'
                'status,command_json,pid,exit_code,details_json,'
                'created_at,updated_at,finished_at) '
                'VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?)',
                ((session_ids[index % len(session_ids)],
                  'github' if index % 3 else 'git',
                  'github.com/playground/latency', 'synthetic history',
                  'write', 'isolated latency fixture',
                  'failed' if index % 16 == 0 else 'succeeded',
                  OPERATION_COMMAND, 0, 1 if index % 16 == 0 else 0,
                  OPERATION_DETAILS,
                  old_ms, old_ms, old_ms)
                 for index in range(start, min(start + 10_000, count))))
        after = connection.execute(
            'SELECT COUNT(*) FROM coordinated_operations').fetchone()[0]
        if after - before != count:
            raise RuntimeError('seeded operation count does not match the request')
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
    return {'enabled': True, 'operations_added': count,
            'operations_before_seed': before, 'operations_after_seed': after,
            'command_bytes': len(OPERATION_COMMAND),
            'details_bytes': len(OPERATION_DETAILS),
            'status_pattern': '15 succeeded, 1 failed per 16 settled writes',
            'seed_method': 'fixture-only SQLite transaction with settled operations'}
