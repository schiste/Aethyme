//! Matching contributions against the index, inside one read transaction.

use super::*;

/// What the read transaction works from.
pub(super) struct ReadInputs<'a> {
    pub(super) scope: &'a [Vec<u8>],
    pub(super) keys: &'a BTreeSet<Vec<u8>>,
    pub(super) query_value: &'a Value,
    pub(super) scoped: &'a [bool],
    pub(super) unreadable: &'a [String],
    pub(super) visibility: &'a dyn Visibility,
    pub(super) now: i64,
    pub(super) use_cache: bool,
}

/// The live, visible contributions under each key, and under the broad-risk
/// bucket.
type Matches = (BTreeMap<Vec<u8>, BTreeSet<Posted>>, BTreeSet<Posted>);

pub(super) fn read_index(
    connection: &rusqlite::Connection,
    inputs: &ReadInputs<'_>,
) -> Result<Read, ContextError> {
    let (by_key, broad) = posted_matches(connection, inputs)?;
    let (cache_key, dependencies) = cache_key_of(
        CACHE_FORMAT,
        inputs.query_value,
        inputs.scoped,
        &by_key,
        &broad,
        inputs.unreadable,
        inputs.visibility,
    );
    // The generation the answer is computed at, for its provenance.
    let computed_generation = generation(connection)?;
    if inputs.use_cache
        && let Some(hit) = lookup(connection, &cache_key, inputs.visibility, inputs.now)?
    {
        return Ok(Read::Hit(hit));
    }
    let (chosen, candidates_truncated) = ranked_candidates(&by_key, inputs.scope);
    let (details, stale_index) = read_details(connection, &by_key, &chosen)?;
    Ok(Read::Fresh {
        details,
        stale_index,
        candidates_truncated,
        cache_key,
        dependencies,
        broad_risk: broad.len(),
        generation: computed_generation,
        revocation: reader_revocation(connection, inputs.visibility.name())?,
    })
}

fn posted_matches(
    connection: &rusqlite::Connection,
    inputs: &ReadInputs<'_>,
) -> Result<Matches, ContextError> {
    let ReadInputs {
        keys,
        visibility,
        now,
        ..
    } = *inputs;
    let mut by_key: BTreeMap<Vec<u8>, BTreeSet<Posted>> = BTreeMap::new();
    let mut statement = connection.prepare(&format!(
        "SELECT p.lineage_record_id, i.brief_record_id,
                (SELECT CASE WHEN count(*) > count(r.until_ms) THEN NULL ELSE max(r.until_ms) END
                 FROM retention_roots r
                 WHERE r.lineage_record_id = p.lineage_record_id AND r.kind = 'contribution'
                   AND r.released_ms IS NULL AND (r.until_ms IS NULL OR r.until_ms > ?2))
         FROM context_postings p JOIN context_indexed i USING (lineage_record_id)
         WHERE p.key = ?3 AND {}",
        LIVE.replace("?1", "p.lineage_record_id")
    ))?;
    for key in keys {
        let posted: BTreeSet<Posted> = statement
            .query_map(rusqlite::params![None::<i64>, now, key], |row| {
                Ok(Posted {
                    id: row.get(0)?,
                    brief: row.get(1)?,
                    until_ms: row.get(2)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .filter(|posted| visibility.visible(&posted.id))
            .collect();
        by_key.insert(key.clone(), posted);
    }
    // The broad-risk bucket: not a match reason, but every answer
    // depends on its version (#662).
    let broad: BTreeSet<Posted> = statement
        .query_map(
            rusqlite::params![None::<i64>, now, vec![TAG_BROAD]],
            |row| {
                Ok(Posted {
                    id: row.get(0)?,
                    brief: row.get(1)?,
                    until_ms: row.get(2)?,
                })
            },
        )?
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .filter(|posted| visibility.visible(&posted.id))
        .collect();
    Ok((by_key, broad))
}

/// Cap the candidates read in detail. They are pre-ranked on the
/// strongest key kind they matched and how many such keys, which is
/// what selection ranks on for all but same-directory matches; the
/// cut is reported, so the result is never complete when it happens.
fn ranked_candidates(
    by_key: &BTreeMap<Vec<u8>, BTreeSet<Posted>>,
    scope: &[Vec<u8>],
) -> (Vec<String>, bool) {
    let scope_paths: BTreeSet<Vec<u8>> = scope.iter().map(|path| posting(TAG_PATH, path)).collect();
    let mut strength: BTreeMap<&str, (u8, usize)> = BTreeMap::new();
    for (key, posted) in by_key {
        let kind = match key[0] {
            TAG_PATH if scope_paths.contains(key) => 0,
            TAG_REF => 1,
            TAG_PATH => 2,
            _ => 3,
        };
        for entry in posted {
            let best = strength.entry(entry.id.as_str()).or_insert((kind, 0));
            if kind < best.0 {
                *best = (kind, 0);
            }
            if kind == best.0 {
                best.1 += 1;
            }
        }
    }
    let mut ranked: Vec<(&str, (u8, usize))> = strength.into_iter().collect();
    ranked.sort_by(|a, b| {
        (a.1.0, std::cmp::Reverse(a.1.1), a.0).cmp(&(b.1.0, std::cmp::Reverse(b.1.1), b.0))
    });
    let candidates_truncated = ranked.len() > candidate_limit();
    let chosen: Vec<String> = ranked
        .into_iter()
        .take(candidate_limit())
        .map(|(id, _)| id.to_string())
        .collect();
    (chosen, candidates_truncated)
}
