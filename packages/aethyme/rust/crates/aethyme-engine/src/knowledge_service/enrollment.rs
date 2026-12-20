//! Operator commands only. Deliberately unreachable through handle, rpc or the JSON schema.
use super::*;
use aethyme_graph_schema::knowledge::{
    Kind, Layer, Node, Visibility,
    domains::{self, Domain, Policy},
};
use std::collections::BTreeSet;

pub(super) fn run(args: &[String]) -> Value {
    if std::env::var("AETHYME_KNOWLEDGE_K6").as_deref() != Ok("1")
        || std::env::var("AETHYME_KNOWLEDGE_K2").as_deref() != Ok("1")
        || args.get(1).map(String::as_str) != Some("--allow-write")
    {
        return error("denied");
    }
    let Ok(root) = std::env::current_dir().and_then(|p| p.canonicalize()) else {
        return error("unavailable");
    };
    execute(&root, &args[0], &args[2..]).unwrap_or_else(error)
}

pub(super) fn isolated(root: &Path) -> bool {
    if !root.join(".git").is_dir()
        || aethyme_graph_storage::ensure_isolated_graph_write(root).is_err()
    {
        return false;
    }
    std::process::Command::new("git")
        .current_dir(root)
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_WORK_TREE")
        .args(["rev-parse", "--show-prefix"])
        .output()
        .is_ok_and(|o| o.status.success() && o.stdout == b"\n")
}

fn entropy() -> Option<[u8; 10]> {
    #[cfg(unix)]
    {
        use std::io::Read;
        let mut bytes = [0; 10];
        std::fs::File::open("/dev/urandom")
            .ok()?
            .read_exact(&mut bytes)
            .ok()?;
        Some(bytes)
    }
    #[cfg(not(unix))]
    {
        None
    }
}

pub(super) fn allocate(
    kind: Kind,
    slug: &str,
    used: &mut BTreeSet<String>,
) -> Result<String, &'static str> {
    domains::allocate(kind, slug, used, entropy)
        .map(|(id, _)| id)
        .map_err(|e| {
            if e == domains::Error::Invalid {
                "invalid"
            } else {
                "unavailable"
            }
        })
}

fn execute(root: &Path, mode: &str, args: &[String]) -> Result<Value, &'static str> {
    if !isolated(root) {
        return Err("denied");
    }
    let snapshot = store::load(root).map_err(|_| "unavailable")?;
    if mode == "curate" {
        return super::curate::invoke(root, &snapshot, args);
    }
    if mode == "mint-id" {
        let [revision, kind, slug] = args else {
            return Err("invalid");
        };
        if snapshot.revision != *revision || snapshot.entries.is_empty() {
            return Err("stale");
        }
        let kind: Kind = serde_json::from_value(json!(kind)).map_err(|_| "invalid")?;
        let mut used = snapshot.entries.into_keys().collect();
        let id = allocate(kind, slug, &mut used)?;
        return Ok(
            json!({"schema_version":1,"ok":true,"status":"ok","revision":revision,"result":{"id":id,"reserved":false}}),
        );
    }
    if mode != "enroll" {
        return Err("invalid");
    }
    if snapshot.revision != "initial" || !snapshot.entries.is_empty() {
        return Err("stale");
    }
    let (request, ids) = plan(args)?;
    let receipt = store::mutate(root, &request, false).map_err(|e| {
        if e == "revision mismatch" {
            "stale"
        } else {
            "unavailable"
        }
    })?;
    Ok(
        json!({"schema_version":1,"ok":true,"status":"ok","revision":receipt.revision,"result":{"ids":ids,"visibility":"private"}}),
    )
}

fn plan(slugs: &[String]) -> Result<(store::Request, Vec<String>), &'static str> {
    if !(1..=32).contains(&slugs.len())
        || slugs.iter().collect::<BTreeSet<_>>().len() != slugs.len()
    {
        return Err("invalid");
    }
    let mut ids = Vec::new();
    let mut changes = Vec::new();
    let mut used = BTreeSet::new();
    for slug in slugs {
        let id = allocate(Kind::Domain, slug, &mut used)?;
        changes.push(store::Change::Create {
            entry: Box::new(store::Entry {
                node: Node {
                    id: id.clone(),
                    kind: Kind::Domain,
                    layer: Layer::Intent,
                    home: None,
                    source: None,
                    partial: false,
                    profile: None,
                },
                governance: Some(Domain {
                    parent: ids.last().cloned(),
                    policy: Policy {
                        visibility: Visibility::Private,
                        denied: BTreeSet::new(),
                    },
                }),
                resource: None,
                terms: None,
                links: BTreeSet::new(),
            }),
        });
        ids.push(id);
    }
    Ok((
        store::Request {
            expected_revision: "initial".into(),
            idempotency_key: format!("enroll:{}", ids[0]),
            changes,
        },
        ids,
    ))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    #[test]
    fn private_chain_and_invalid_input() {
        let (request, ids) = plan(&["product".into(), "queue".into()]).unwrap();
        assert_eq!(request.expected_revision, "initial");
        for (i, c) in request.changes.iter().enumerate() {
            let store::Change::Create { entry } = c else {
                panic!()
            };
            assert!(domains::valid_id(Kind::Domain, &ids[i]));
            assert_eq!(entry.node.id, ids[i]);
            let governance = entry.governance.as_ref().unwrap();
            assert_eq!(governance.policy.visibility, Visibility::Private);
            assert_eq!(
                governance.parent,
                if i == 0 {
                    None
                } else {
                    Some(ids[i - 1].clone())
                }
            );
        }
        assert!(plan(&[]).is_err());
        assert!(plan(&["bad/slug".into()]).is_err());
        assert!(plan(&["a".into(), "a".into()]).is_err());
        assert_eq!(
            run(&["enroll".into(), "product".into()])["status"],
            "denied"
        );
    }

    #[test]
    fn reject_linked_metadata() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::write(root.join(".git"), "gitdir: elsewhere").unwrap();
        assert_eq!(execute(root, "enroll", &["a".into()]), Err("denied"));
        assert!(!root.join(".aethyme").exists());
    }
}
