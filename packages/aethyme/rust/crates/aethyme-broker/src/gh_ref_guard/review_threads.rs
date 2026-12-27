//! Parsing review-thread requests.

use super::*;

/// IDs are used as GraphQL variables and are retained as opaque, single-token
/// values for lock-scope recovery.
pub(crate) fn is_review_thread_node_id(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_graphic())
}

/// Parse an exact review-thread lookup or mutation from the arguments after
/// `gh api`. Unknown flags, extra GraphQL fields and additional mutations
/// remain unverifiable.
pub(super) fn parse_review_thread_request<'a>(
    tokens: &[&'a str],
) -> Option<ReviewThreadRequest<'a>> {
    let mut method = None;
    let mut endpoint = None;
    let mut query: Option<(&str, usize)> = None;
    let mut thread_id: Option<(&str, usize)> = None;
    let mut body = None;
    let mut index = 0;

    while index < tokens.len() {
        let token = tokens[index];
        index += 1;
        match token {
            "-X" | "--method" if method.is_none() => {
                method = Some(tokens.get(index).copied()?);
                index += 1;
            }
            "-f" | "-F" => {
                let value_index = index;
                let field = *tokens.get(index)?;
                index += 1;
                let (name, value) = field.split_once('=')?;
                // `-F key=@file` reads outside this command's reviewed input.
                if token == "-F" && value.starts_with('@') {
                    return None;
                }
                match name {
                    "query" if query.is_none() => query = Some((value, value_index)),
                    "threadId" if thread_id.is_none() => thread_id = Some((value, value_index)),
                    "body" if body.is_none() => body = Some(value),
                    _ => return None,
                }
            }
            _ if token.starts_with('-') => return None,
            _ if endpoint.is_none() => endpoint = Some(token),
            _ => return None,
        }
    }

    if method? != "POST" || endpoint? != "graphql" {
        return None;
    }
    let (query, query_value_index) = query?;
    let (thread_id, thread_id_value_index) = thread_id?;
    if !is_review_thread_node_id(thread_id) {
        return None;
    }
    let kind = match (query, body.is_some()) {
        (REVIEW_THREAD_LOOKUP_QUERY, false) => ReviewThreadRequestKind::Lookup,
        (REVIEW_THREAD_REPLY_QUERY, true) => ReviewThreadRequestKind::Reply,
        (REVIEW_THREAD_RESOLVE_QUERY, false) => ReviewThreadRequestKind::Resolve,
        _ => return None,
    };
    Some(ReviewThreadRequest {
        kind,
        thread_id,
        query_value_index,
        thread_id_value_index,
    })
}

pub(super) fn parsed_review_thread_request(args: &[String]) -> Option<ReviewThreadRequest<'_>> {
    let tokens: Vec<&str> = args.iter().map(String::as_str).collect();
    let ["api", rest @ ..] = tokens.as_slice() else {
        return None;
    };
    parse_review_thread_request(rest)
}

pub(crate) fn is_review_thread_lookup(args: &[String]) -> bool {
    parsed_review_thread_request(args)
        .is_some_and(|request| request.kind == ReviewThreadRequestKind::Lookup)
}
