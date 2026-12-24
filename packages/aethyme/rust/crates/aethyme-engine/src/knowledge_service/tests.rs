use super::*;
mod operations;
mod reads;
mod surfaces;

#[test]
fn same_protocol() {
    let root = Path::new(".");
    for operation in ["propose", "capabilities", "verify", "unknown"] {
        let request = json!({"schema_version":1,"operation":operation,"revision":"obsolete"});
        let mut direct = handle(root, &request.to_string(), false);
        let framed=rpc(root,&json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"knowledge","arguments":request}}),false).unwrap();
        let mut reply: Value =
            serde_json::from_str(framed["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        direct.as_object_mut().unwrap().remove("knowledge_coverage");
        reply.as_object_mut().unwrap().remove("knowledge_coverage");
        assert_eq!(direct, reply);
    }
}
#[test]
fn skew_and_authority() {
    for (schema, op, expected) in [
        (2, "read", "incompatible"),
        (1, "transition", "denied"),
        (1, "link", "denied"),
        (1, "unknown", "invalid"),
    ] {
        let request =
            serde_json::from_value(json!({"schema_version":schema,"operation":op})).unwrap();
        assert_eq!(
            dispatch::call(Path::new("."), request, false)["status"],
            expected
        );
    }
}
#[test]
fn pages_and_offline_artifacts() {
    let report = json!({"revision":"r","citations":[{"title":"<script>"},{"title":"next"}],"trust_policy":{"degraded":true}});
    let first = dispatch::page(report.clone(), 0, 1, false);
    assert_eq!(first["status"], "partial");
    assert_eq!(first["next_cursor"], 1);
    let last = dispatch::page(report.clone(), 1, 1, false);
    assert!(last["next_cursor"].is_null());
    assert_eq!(last["result"]["citations"][0]["title"], "next");
    assert!(
        !dispatch::page(report, 0, 1, true)["result"]["html"]
            .as_str()
            .unwrap()
            .contains("<script>")
    );
}

#[test]
fn cancellation_and_unauthorized_collections_do_not_read() {
    for (fields, code) in [
        (json!({"collection":"private"}), "denied"),
        (json!({"cancelled":true}), "cancelled"),
    ] {
        let mut req = fields;
        req["operation"] = json!("health");
        req["schema_version"] = json!(1);
        let request = serde_json::from_value(req).unwrap();
        assert_eq!(
            dispatch::call(Path::new("/missing"), request, false)["status"],
            code
        );
    }
}
