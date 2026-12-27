//! Planning a collection.

use super::*;

fn plan_digest(items: &[GcItem], entities: &[GcEntity]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"aethyme collaboration gc plan v0\0");
    for item in items {
        hasher.update(format!("{:?}\0{}\0{}\0", item.kind, item.relpath, item.bytes).as_bytes());
    }
    for entity in entities {
        hasher.update(format!("{entity:?}\0").as_bytes());
    }
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct StoredPlan {
    pub(super) items: Vec<(String, String, u64)>,
    pub(super) entities: Vec<(String, String)>,
}

pub(super) fn kind_name(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Object => "object",
        ItemKind::SpoolTemporary => "spool_temporary",
        ItemKind::OperationLock => "operation_lock",
        ItemKind::ViewGeneration => "view_generation",
        ItemKind::ViewBuild => "view_build",
    }
}

/// Survey the archive and record a plan. Removes nothing.
pub fn plan(store: &mut CollaborationStore, options: &GcOptions) -> Result<GcPlan, GcError> {
    let _authority = crate::local_authority::archive_guard(store)?;
    options.validate()?;
    let survey = survey(store, options, None, &BTreeSet::new())?;
    let reclaimable: Vec<GcItem> = survey.candidates.into_values().collect();
    let entities: Vec<GcEntity> = survey.entities.into_iter().collect();
    let digest = plan_digest(&reclaimable, &entities);
    let created_ms = options.now();
    let reclaimable_bytes = reclaimable.iter().map(|item| item.bytes).sum();
    let next_action = if let Some(blocker) = survey.blockers.first() {
        match blocker.kind {
            "capture_in_progress" => "wait for running captures to finish, then plan again".into(),
            "unrecovered_capture" => {
                "run collaboration_capture::recover, then plan again".to_string()
            }
            "interrupted_gc" => "run collaboration_gc::resume, then plan again".into(),
            _ => format!(
                "repair the store before reclaiming anything: {}",
                blocker.detail
            ),
        }
    } else if reclaimable.is_empty() && entities.is_empty() {
        "nothing to reclaim".into()
    } else {
        format!("collaboration_gc::apply with digest {digest}")
    };
    if survey.blockers.is_empty() && !(reclaimable.is_empty() && entities.is_empty()) {
        let stored = StoredPlan {
            items: reclaimable
                .iter()
                .map(|item| {
                    (
                        kind_name(item.kind).into(),
                        item.relpath.clone(),
                        item.bytes,
                    )
                })
                .collect(),
            entities: entities
                .iter()
                .map(|entity| match entity {
                    GcEntity::Snapshot(id) => ("snapshot".into(), id.clone()),
                    GcEntity::Contribution(id) => ("contribution".into(), id.clone()),
                })
                .collect(),
        };
        store.connection().execute(
            "INSERT OR REPLACE INTO gc_plans (digest, body, created_ms) VALUES (?1, ?2, ?3)",
            rusqlite::params![
                digest,
                serde_json::to_string(&stored).expect("plans serialize"),
                created_ms
            ],
        )?;
    }
    Ok(GcPlan {
        digest,
        created_ms,
        grace_ms: options.grace_ms,
        retained: survey.retained,
        protected_bytes: survey.protected_bytes,
        unknown: survey.unknown,
        reclaimable,
        reclaimable_bytes,
        entities,
        blockers: survey.blockers,
        next_action,
    })
}
