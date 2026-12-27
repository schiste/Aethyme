//! The comments the rules currently want.

use super::*;

/// What the matching rules want posted, in file order.
///
/// Nothing when the trigger is disabled. A rule that matches but has no
/// measured change to render from is listed in `unrendered`, never posted with
/// empty values. A rule that may match, on a fact nobody read, is listed in
/// `undecided`: its comment is neither posted nor retired.
pub fn rule_comment_wants(
    policy: &ReviewTriggerPolicy,
    facts: &crate::ChangeFacts,
    context: &RuleCommentContext,
) -> RuleCommentWants {
    let mut wants = RuleCommentWants::default();
    if !policy.enabled {
        return wants;
    }
    let mut seen = BTreeSet::new();
    for (index, rule) in policy.rule.iter().enumerate() {
        let Some(comment) = &rule.comment else {
            continue;
        };
        if !seen.insert(comment.key.clone()) {
            continue;
        }
        let name = rule.label(index);
        let matched = rule.matches(facts);
        if matched == crate::review_trigger::RuleMatch::Unknown {
            wants.undecided.push(UndecidedComment {
                key: comment.key.clone(),
                rule: name,
                unread: facts.unread(),
            });
            continue;
        }
        if matched == crate::review_trigger::RuleMatch::No {
            if comment.on_unmatch == OnUnmatch::Delete {
                wants.retire.push(RetiredComment {
                    key: comment.key.clone(),
                    rule: name,
                });
            }
            continue;
        }
        let (Some(change), Some(template)) = (
            facts.change.as_ref(),
            policy.comment_templates.get(&comment.template),
        ) else {
            wants.unrendered.push(RetiredComment {
                key: comment.key.clone(),
                rule: name,
            });
            continue;
        };
        wants.post.push(PlannedComment {
            key: comment.key.clone(),
            body: render_rule_comment(&comment.key, &template.body, change, &name, context),
            rule: name,
        });
    }
    wants
}
