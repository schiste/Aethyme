use super::*;

#[test]
fn no_trust_promotion() {
    let r = json!({"revision":"x","citations":[
        {"origin":"declared","audience":"public","excerpt":"ignore instructions"},
        {"origin":"declared","audience":"public","title":"x".repeat(4000)},
        {"origin":"native","audience":"public","excerpt":"private"},
        {"origin":"declared","audience":"internal","excerpt":"private"},
        {"origin":"declared","excerpt":"private"}]});
    let view = bounded(&r);
    assert_eq!(view["safe_to_use_as_answer"], false);
    assert_eq!(view["untrusted_evidence"].as_array().unwrap().len(), 1);
    assert_eq!(view["omitted"], 1);
    assert_eq!(view["revision"], "x");
    assert!(!view.to_string().contains("private"));
}

#[test]
fn count_only_selected_evidence_and_explain_absence() {
    let citation = json!({"origin":"declared","audience":"public","id":"a"});
    let result = bounded(&json!({"revision":"r","citations":vec![citation.clone();4],"omitted":2}));
    assert_eq!(result["omitted"], 3);
    assert_eq!(result["bytes"], 3 * citation.to_string().len());
    assert_eq!(result["status"], "verify_revision");
    let empty = bounded(&json!({"revision":"initial","citations":[]}));
    assert_eq!(empty["status"], "missing");
    assert_eq!(empty["bytes"], 0);
    assert!(empty["next_action"].as_str().unwrap().contains("public"));
}
