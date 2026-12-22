"""Seed old lease-release requests in an isolated broker latency Playground."""
import json
import time

from broker_latency_history import _fixture_database, validate_history_count


MAX_RELEASE_REQUEST_HISTORY = 15_000
REQUEST_REASON = 'isolated latency fixture ' + 'x' * 140
OUTCOME_REASON = 'isolated fixture ' + 'x' * 56


def seed_release_request_history(root, repo, count, fixture_path):
    """Keep the request path exercised without copying private event payloads."""
    count = validate_history_count(
        count, MAX_RELEASE_REQUEST_HISTORY, 'release request history count')
    if count == 0:
        return {'enabled': False, 'requests_added': 0}
    connection, session_ids = _fixture_database(
        root, repo, fixture_path, 'events',
        {'id', 'schema_version', 'ts', 'kind', 'session_id', 'payload_json'})
    if len(session_ids) < 2:
        connection.close()
        raise RuntimeError('release request fixture needs at least two sessions')
    try:
        before = connection.execute(
            "SELECT COUNT(*) FROM events WHERE kind='lease.release_requested'"
        ).fetchone()[0]
        if before:
            raise RuntimeError('fixture already contains release-request history')
        active = connection.execute(
            'SELECT session_id,path FROM leases WHERE released_at IS NULL LIMIT 1'
        ).fetchone()
        requesters = session_ids[:min(517, len(session_ids))]
        holders = session_ids[-min(2181, len(session_ids)):]
        old_ms = int(time.time() * 1000) - 14 * 86_400_000
        request_ids = []
        connection.execute('BEGIN IMMEDIATE')
        for index in range(count):
            if index == 0 and active:
                holder, path = active
                requester = next(sid for sid in session_ids if sid != holder)
            else:
                holder = holders[index % len(holders)]
                requester = requesters[index % len(requesters)]
                if requester == holder:
                    requester = next(sid for sid in session_ids if sid != holder)
                path = 'fixture/release-request'
            payload = json.dumps({
                'path': path, 'requester_session_id': requester,
                'holder_session_id': holder, 'reason': REQUEST_REASON,
            }, separators=(',', ':'))
            cursor = connection.execute(
                'INSERT INTO events (schema_version,ts,kind,session_id,payload_json) '
                'VALUES (?,?,?,?,?)',
                (1, old_ms, 'lease.release_requested', requester, payload))
            request_ids.append(cursor.lastrowid)
        grant_count = min(count - 1, round(count * 6161 / 11183))
        ack_count = min(count - 1 - grant_count, round(count * 252 / 11183))
        decline_count = min(
            count - 1 - grant_count - ack_count, round(count * 48 / 11183))
        outcomes = (
            [('lease.release_granted', request_id)
             for request_id in request_ids[1:1 + grant_count]]
            + [('lease.release_acked', request_id)
               for request_id in request_ids[1 + grant_count:1 + grant_count + ack_count]]
            + [('lease.release_declined', request_id)
               for request_id in request_ids[
                   1 + grant_count + ack_count:
                   1 + grant_count + ack_count + decline_count]]
        )
        connection.executemany(
            'INSERT INTO events (schema_version,ts,kind,session_id,payload_json) '
            'VALUES (?,?,?,?,?)',
            ((1, old_ms, kind, None,
              json.dumps({'request_id': request_id, 'reason': OUTCOME_REASON},
                         separators=(',', ':')))
             for kind, request_id in outcomes))
        after = connection.execute(
            "SELECT COUNT(*) FROM events WHERE kind='lease.release_requested'"
        ).fetchone()[0]
        if after - before != count:
            raise RuntimeError('seeded release request count does not match the request')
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
    return {
        'enabled': True, 'requests_added': count, 'requests_before_seed': before,
        'requests_after_seed': after, 'grants_added': grant_count,
        'acks_added': ack_count, 'declines_added': decline_count,
        'requester_diversity_target': len(requesters),
        'holder_diversity_target': len(holders),
        'active_holder_overlap_added': int(active is not None),
        'seed_method': 'fixture-only SQLite transaction with old synthetic requests',
    }
