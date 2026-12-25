//! Rendering a prompt with PR text quoted as data.

use super::*;

/// Quote PR-controlled text as one inert line of data.
fn quote_untrusted(value: &str) -> String {
    let flattened: String = value
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    serde_json::to_string(&flattened).unwrap_or_else(|_| "\"\"".into())
}

fn plain(value: &str) -> String {
    value
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect()
}

pub fn render_repository_prompt(
    subscription: &RepositoryDeliverySubscription,
    watch: &RepositoryWatch,
    event: &RepositoryWatchEvent,
    template: Option<&str>,
) -> String {
    let body = match subscription.policy {
        RepositoryDeliveryPolicy::Review => template.unwrap_or(DEFAULT_REVIEW_PROMPT),
        RepositoryDeliveryPolicy::Notify => {
            "Aethyme: pull request {{repo}}#{{number}} was {{event}}.\nURL: {{url}}\nHead: {{head}} (draft: {{draft}})\nAuthor: {{author}}\nTitle: {{title}}\n\nThis subscription only notifies; it does not ask for any action."
        }
    };
    let mut out = String::new();
    let mut rest = body;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            break;
        };
        let value = match after[..end].trim() {
            "number" => event.pr_number.to_string(),
            "title" => quote_untrusted(&event.title),
            "author" => quote_untrusted(event.author.as_deref().unwrap_or("unknown")),
            "url" => plain(event.url.as_deref().unwrap_or("")),
            "head" => plain(&event.head_sha),
            "draft" => event.is_draft.to_string(),
            "repo" => plain(&watch.display_repository),
            "event" => event.kind.as_str().replace('_', " "),
            _ => String::new(),
        };
        out.push_str(&value);
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    out.push_str("\n\n");
    out.push_str(UNTRUSTED_NOTICE);
    out.push('\n');
    out
}
