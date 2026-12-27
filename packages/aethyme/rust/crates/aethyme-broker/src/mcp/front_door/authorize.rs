use super::*;

pub(super) fn host_matches(host: &str, port: u16) -> bool {
    [
        format!("127.0.0.1:{port}"),
        format!("localhost:{port}"),
        format!("[::1]:{port}"),
    ]
    .iter()
    .any(|allowed| host.eq_ignore_ascii_case(allowed))
}

pub(super) fn authorize(shared: &Shared, request: &Request) -> Result<(), Refusal> {
    let denied = || refusal(401, "unauthorized", "a valid bearer token is required");
    if request.count("authorization") != 1 {
        return Err(denied());
    }
    let header = request.header("authorization").unwrap_or_default();
    let presented = header
        .split_once(' ')
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .map(|(_, token)| token.trim())
        .ok_or_else(denied)?;
    let expected = shared.config.tokens.read().map_err(|error| {
        refusal(
            503,
            "token_unavailable",
            format!("the front-door token cannot be used ({error})"),
        )
    })?;
    if constant_time_eq(presented.as_bytes(), expected.as_bytes()) {
        Ok(())
    } else {
        Err(denied())
    }
}

pub(super) fn valid_server_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= SERVER_NAME_MAX
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

/// What every request must pass before its body is read: the Host and
/// Origin checks, then the token.
pub(super) fn precheck(shared: &Shared, request: &Request) -> Result<(), Refusal> {
    // Anything from a browser page, or aimed at another name, goes first.
    if request.count("host") != 1
        || !host_matches(request.header("host").unwrap_or_default(), shared.port)
    {
        return Err(refusal(
            403,
            "host_refused",
            "the Host header is not this endpoint",
        ));
    }
    if request.header("origin").is_some() {
        return Err(refusal(
            403,
            "origin_refused",
            "requests with an Origin header are refused",
        ));
    }
    authorize(shared, request)?;
    Ok(())
}
