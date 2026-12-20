use super::*;
#[test]
fn paired_quality_rejects_mixed_denominators_and_hides_task_details() {
    let mut v = json!({"schema_version":"aethyme-retrieval-monitor-v1","split":"tuning","k":3,"private":"secret"});
    for name in [
        "precision",
        "recall",
        "candidate_recall",
        "ndcg",
        "grounded_answer",
        "unsafe",
    ] {
        v["metrics"][name] = json!({"n":30,"unknown":3,"baseline":0.8,"candidate":0.5,"delta":-0.3,"ci95":[-0.4,-0.2],"label":"secret"});
    }
    let out = project(&v).unwrap();
    assert!(!out.to_string().contains("secret"));
    assert_eq!(out["precision"]["ci95"][1], -0.2);
    v["metrics"]["precision"]["unknown"] = json!(4);
    assert!(project(&v).is_none());
    v["metrics"]["precision"] = json!({"n":0,"unknown":33});
    assert!(project(&v).unwrap()["precision"]["candidate"].is_null());
    v["metrics"]["recall"]["delta"] = json!(0.3);
    assert!(project(&v).is_none());
}
#[test]
fn small_samples_cannot_claim_uncertainty_bounds() {
    let mut r = json!({"baseline":0.4,"candidate":0.6,"delta":0.2,"ci95":[0.0,0.2]});
    assert!(metric(&r, 3, 1).is_none());
    r["ci95"] = Value::Null;
    assert_eq!(metric(&r, 3, 1).unwrap()["unknown"], 1);
    assert!(metric(&r, 0, 4).is_none());
}
