//! What the broker databases say about linked sessions.

use super::*;

impl BrokerDbs {
    /// A reader that reads each session once. Its answers may be as old as
    /// the reader, so they may keep a transcript but never release one.
    pub fn remembering() -> Self {
        Self {
            remembered: Some(BTreeMap::new()),
            ..Self::default()
        }
    }

    fn connection(&mut self, path: &Path) -> Option<&Connection> {
        self.open
            .entry(path.to_path_buf())
            .or_insert_with(|| open_broker_db(path).ok())
            .as_ref()
    }

    /// What the broker databases say about the sessions in `links`.
    pub fn linkage(&mut self, links: &[(PathBuf, i64)]) -> Linkage {
        if links.is_empty() {
            return Linkage::Unlinked;
        }
        let mut groups = BTreeMap::<&Path, Vec<i64>>::new();
        for (db, id) in links {
            groups.entry(db).or_default().push(*id);
        }
        let mut sessions = BTreeMap::new();
        for (db, mut ids) in groups {
            if let Some(known) = self.remembered.as_ref().and_then(|all| all.get(db)) {
                ids.retain(|id| match known.get(id) {
                    Some(session) => {
                        sessions.insert((db, *id), session.clone());
                        false
                    }
                    None => true,
                });
                if ids.is_empty() {
                    continue;
                }
            }
            let Ok(keys) = serde_json::to_string(&ids) else {
                return Linkage::Unreadable;
            };
            #[cfg(test)]
            {
                self.session_queries += 1;
            }
            let Some(conn) = self.connection(db) else {
                return Linkage::Unreadable;
            };
            // One bound parameter even for histories beyond SQLite's variable limit.
            let Ok(mut statement) = conn.prepare(
                "SELECT id, cleanup_state, worktree_path, last_activity_at
                 FROM sessions WHERE id IN (SELECT value FROM json_each(?1))",
            ) else {
                return Linkage::Unreadable;
            };
            let Ok(rows) = statement.query_map([keys], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<i64>>(3)?,
                ))
            }) else {
                return Linkage::Unreadable;
            };
            let Ok(rows) = rows.collect::<Result<Vec<_>, _>>() else {
                return Linkage::Unreadable;
            };
            // Finish reading before probing checkouts on the filesystem.
            drop(statement);
            for (id, cleanup_state, worktree, last_activity_ms) in rows {
                let session = LinkedSession {
                    cleanup_state,
                    checkout: checkout_state(Path::new(&worktree)),
                    last_activity_ms,
                };
                if let Some(all) = self.remembered.as_mut() {
                    all.entry(db.to_path_buf())
                        .or_default()
                        .insert(id, session.clone());
                }
                sessions.insert((db, id), session);
            }
        }
        // Keep input order and multiplicity. A single missing row invalidates the batch.
        links
            .iter()
            .map(|(db, id)| sessions.get(&(db.as_path(), *id)).cloned())
            .collect::<Option<Vec<_>>>()
            .map_or(Linkage::Unreadable, Linkage::Linked)
    }
}

/// Whether a checkout directory exists. Never follows a symbolic link: a
/// link left where a checkout was still counts as present.
pub(crate) fn checkout_state(path: &Path) -> CheckoutState {
    match fs::symlink_metadata(path) {
        Ok(_) => CheckoutState::Present,
        Err(error) if error.kind() == io::ErrorKind::NotFound => CheckoutState::Absent,
        Err(_) => CheckoutState::Unknown,
    }
}
