//! Planning comment changes from what exists.

use super::*;

/// Compare what the rules want with the comments already there.
///
/// `existing` is `None` when the pull request's comments could not be read, or
/// could not be attributed to the broker's own identity. Nothing is written
/// then: a create could duplicate a comment that is already there, and an edit
/// could land on somebody else's. `suppressed` names a reason the pull request
/// gets no rule comment at all.
pub fn plan_rule_comments(
    wants: &RuleCommentWants,
    existing: Option<&BTreeMap<String, OwnedComment>>,
    suppressed: Option<&str>,
) -> RuleCommentPlan {
    let mut plan = RuleCommentPlan::default();
    for unrendered in &wants.unrendered {
        plan.decisions.push(RuleCommentDecision {
            key: unrendered.key.clone(),
            rule: unrendered.rule.clone(),
            decision: "suppressed",
            why: Some("the change was not measured, so there is nothing to render".into()),
            body: None,
        });
    }
    for undecided in &wants.undecided {
        plan.decisions.push(RuleCommentDecision {
            key: undecided.key.clone(),
            rule: undecided.rule.clone(),
            decision: "suppressed",
            why: Some(format!(
                "whether the rule matches was not determined, so its comment is left as it is; \
                 not read: {}",
                undecided.unread
            )),
            body: None,
        });
    }
    let blocked = suppressed.map(str::to_string).or_else(|| {
        existing.is_none().then(|| {
            "the pull request's comments could not be read as the broker's own; a create could \
             duplicate one and an edit could land on somebody else's"
                .to_string()
        })
    });
    if let Some(why) = blocked {
        for planned in &wants.post {
            plan.decisions.push(RuleCommentDecision {
                key: planned.key.clone(),
                rule: planned.rule.clone(),
                decision: "suppressed",
                why: Some(why.clone()),
                body: Some(planned.body.clone()),
            });
        }
        for retired in &wants.retire {
            plan.decisions.push(RuleCommentDecision {
                key: retired.key.clone(),
                rule: retired.rule.clone(),
                decision: "suppressed",
                why: Some(why.clone()),
                body: None,
            });
        }
        return plan;
    }
    let existing = existing.expect("checked above");
    for planned in &wants.post {
        let (decision, action) = match existing.get(&planned.key) {
            Some(current) if current.body.trim() == planned.body.trim() => ("none", None),
            Some(current) => (
                "update",
                Some(RuleCommentAction::Update {
                    key: planned.key.clone(),
                    rule: planned.rule.clone(),
                    comment_id: current.id,
                    body: planned.body.clone(),
                }),
            ),
            None => (
                "create",
                Some(RuleCommentAction::Create {
                    key: planned.key.clone(),
                    rule: planned.rule.clone(),
                    body: planned.body.clone(),
                }),
            ),
        };
        plan.decisions.push(RuleCommentDecision {
            key: planned.key.clone(),
            rule: planned.rule.clone(),
            decision,
            why: None,
            body: Some(planned.body.clone()),
        });
        plan.actions.extend(action);
    }
    for retired in &wants.retire {
        let Some(current) = existing.get(&retired.key) else {
            continue;
        };
        plan.decisions.push(RuleCommentDecision {
            key: retired.key.clone(),
            rule: retired.rule.clone(),
            decision: "delete",
            why: Some("the rule no longer matches and says `on_unmatch = \"delete\"`".into()),
            body: None,
        });
        plan.actions.push(RuleCommentAction::Delete {
            key: retired.key.clone(),
            rule: retired.rule.clone(),
            comment_id: current.id,
        });
    }
    plan
}

/// The broker's own rule comments on a pull request, by key.
///
/// Takes `(id, author, body)`; only comments whose author is `viewer` -- the
/// identity `gh` acts as -- count. Anyone can paste a marker into a comment,
/// and the broker must never adopt, edit or delete one it did not write. The
/// first comment per key wins.
pub fn own_rule_comments<'a>(
    comments: impl IntoIterator<Item = (i64, &'a str, &'a str)>,
    viewer: &str,
) -> BTreeMap<String, OwnedComment> {
    let mut found = BTreeMap::new();
    for (id, author, body) in comments {
        if author != viewer {
            continue;
        }
        if let Some(key) = rule_comment_key(body) {
            found.entry(key.to_string()).or_insert(OwnedComment {
                id,
                body: body.to_string(),
            });
        }
    }
    found
}
