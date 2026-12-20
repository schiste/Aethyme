use super::*;

fn forest(tree: &Snapshot) -> domains::Forest {
    tree.entries
        .iter()
        .filter_map(|(id, e)| Some((id.clone(), e.governance.clone()?)))
        .collect()
}

impl Context {
    pub(super) fn approved(&self, id: &str) -> bool {
        self.human_authorities.iter().any(|reviewer| {
            !reviewer.trim().is_empty()
                && self
                    .approvals
                    .contains(&(self.subject.clone(), id.into(), reviewer.clone()))
        })
    }
}

impl Report {
    pub(super) fn protect(&mut self, base: &Snapshot, candidate: &Snapshot, ctx: &Context) {
        let old = forest(base);
        let new = forest(candidate);
        for (id, prior) in &base.entries {
            if candidate.entries.get(id) == Some(prior) {
                continue;
            }
            let Some(entry) = candidate.entries.get(id) else {
                if !ctx.approved(id) {
                    self.review_required.insert(id.clone());
                    self.add(
                        Rule::Transition,
                        id,
                        Verdict::Fail,
                        "deletion requires approval",
                    );
                }
                continue;
            };
            let (Ok((before, _)), Ok((after, _))) = (
                domains::resolve(&old, prior.domain().unwrap_or_default()),
                domains::resolve(&new, entry.domain().unwrap_or_default()),
            ) else {
                self.add(
                    Rule::Policy,
                    id,
                    Verdict::Error,
                    "unresolved effective policy",
                );
                continue;
            };
            let widened = prior
                .resource
                .as_ref()
                .zip(entry.resource.as_ref())
                .is_some_and(|(a, b)| b.lifecycle.visibility < a.lifecycle.visibility);
            let dropped = prior.resource.is_some() && entry.resource.is_none();
            if (widened
                || dropped
                || after.visibility < before.visibility
                || !after.denied.is_superset(&before.denied)
                || before.denied.contains("amend"))
                && !ctx.approved(id)
            {
                self.review_required.insert(id.clone());
                self.add(
                    Rule::Policy,
                    id,
                    Verdict::Fail,
                    "trusted base disallows widening or amendment",
                );
            }
        }
        for (id, entry) in &candidate.entries {
            if base.entries.contains_key(id) {
                continue;
            }
            let mut domain = entry.domain().ok();
            while let Some(key) = domain {
                if old.contains_key(key) {
                    if domains::resolve(&old, key).is_ok_and(|(p, _)| p.denied.contains("create"))
                        && !ctx.approved(id)
                    {
                        self.add(
                            Rule::Policy,
                            id,
                            Verdict::Fail,
                            "trusted ancestor disallows creation",
                        );
                    }
                    break;
                }
                domain = new.get(key).and_then(|d| d.parent.as_deref());
            }
        }
    }

    pub(super) fn apply_exceptions(&mut self, ctx: &Context) {
        for exception in &ctx.exceptions {
            let target = &exception.target;
            if exception.subject != ctx.subject
                || exception.expires_ms <= ctx.now_ms
                || exception.reason.trim().is_empty()
                || exception.reviewer.trim().is_empty()
                || !ctx.human_authorities.contains(&exception.reviewer)
                || exception.rule != Rule::Policy
            {
                self.add(
                    Rule::Policy,
                    target,
                    Verdict::Error,
                    "invalid, expired or out-of-scope exception",
                );
                continue;
            }
            if let Some(f) = self.findings.iter_mut().find(|f| {
                f.verdict == Verdict::Fail
                    && f.rule == exception.rule
                    && f.target == *target
                    && !f.excepted
            }) {
                f.excepted = true;
            } else {
                self.add(
                    Rule::Policy,
                    target,
                    Verdict::Error,
                    "exception does not match a finding",
                );
            }
        }
    }
}
