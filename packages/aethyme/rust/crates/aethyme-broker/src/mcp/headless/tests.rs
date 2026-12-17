use super::{launch, relay::forward, slots::Slots};
use std::time::Duration;

#[test]
fn only_dedicated_headless_launches() {
    let path = "/opt/bin/chrome-devtools-mcp".to_string();
    let (cmd, idle) = launch(std::slice::from_ref(&path)).unwrap();
    assert_eq!(idle.as_secs(), 300);
    assert_eq!(
        cmd.get_args().collect::<Vec<_>>(),
        [
            "--headless",
            "--isolated",
            "--no-usage-statistics",
            "--idleTimeout",
            "300s"
        ]
    );
    for arg in [
        "--autoConnect",
        "--browserUrl=http://localhost:9222",
        "--userDataDir=/main",
        "--wsEndpoint=ws://localhost",
        "0",
    ] {
        assert!(launch(&[path.clone(), arg.into()]).is_err());
    }
    assert!(launch(&["/opt/bin/Chrome".into()]).is_err());
}

#[test]
fn discovery_is_free_and_capacity_returns_after_last_answer() {
    let dir = tempfile::tempdir().unwrap();
    let new = || Slots {
        directory: dir.path().into(),
        limit: || 3,
        hold: Duration::ZERO,
        lease: None,
        pending: Default::default(),
        deadline: None,
    };
    let mut owners = [new(), new(), new()];
    for owner in &mut owners {
        assert!(owner.admit("1".into()).unwrap());
    }
    let mut other = new();
    let mut server = Vec::new();
    let mut client = Vec::new();
    let list = br#"{"method":"tools/list","id":9}"#;
    forward(true, list.to_vec(), &mut other, &mut server, &mut client).unwrap();
    assert!(server.starts_with(list));
    server.clear();
    let call = br#"{"method":"tools/call","id":"a"}"#;
    forward(true, call.to_vec(), &mut other, &mut server, &mut client).unwrap();
    assert!(server.is_empty());
    let reply: serde_json::Value = serde_json::from_slice(&client).unwrap();
    assert_eq!(reply["id"], "a");
    assert_eq!(reply["error"]["data"]["retryable"], true);
    let first = &mut owners[0];
    forward(true, call.to_vec(), first, &mut server, &mut client).unwrap();
    assert!(server.starts_with(call));
    first.answered("1");
    first.expire();
    assert!(!other.admit("2".into()).unwrap());
    forward(
        false,
        br#"{"id":"a","result":{}}"#.to_vec(),
        first,
        &mut server,
        &mut client,
    )
    .unwrap();
    first.expire();
    assert!(other.admit("2".into()).unwrap());
    drop(other);
    assert!(new().admit("3".into()).unwrap());
}

#[test]
fn pressure_counts_existing_holders_in_higher_slots() {
    let dir = tempfile::tempdir().unwrap();
    let new = || Slots {
        directory: dir.path().into(),
        limit: || 3,
        hold: Duration::ZERO,
        lease: None,
        pending: Default::default(),
        deadline: None,
    };
    let mut low = new();
    let mut high = new();
    assert!(low.admit("1".into()).unwrap());
    assert!(high.admit("1".into()).unwrap());
    drop(low);
    let mut next = new();
    next.limit = || 1;
    assert!(!next.admit("1".into()).unwrap());
    assert!(high.admit("2".into()).unwrap());
    drop(high);
    assert!(next.admit("1".into()).unwrap());
}
