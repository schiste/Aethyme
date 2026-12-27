use super::*;

pub(super) fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        202 => "Accepted",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        411 => "Length Required",
        413 => "Payload Too Large",
        415 => "Unsupported Media Type",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "Status",
    }
}

pub(super) fn read_capped_line(
    reader: &mut impl BufRead,
    line: &mut String,
    left: &mut usize,
) -> io::Result<usize> {
    let limit = u64::try_from(*left).unwrap_or(u64::MAX).saturating_add(1);
    let read = reader.take(limit).read_line(line)?;
    if read > *left {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "head too large"));
    }
    *left -= read;
    Ok(read)
}

/// Read one request. `precheck` sees the request line and headers (an empty
/// body) and can refuse it before any body is read, so an unauthenticated
/// client never makes the door buffer a large body.
pub(super) fn read_request(
    stream: &TcpStream,
    precheck: &dyn Fn(&Request) -> Result<(), Refusal>,
) -> Result<Request, Refusal> {
    let bad = |message: &str| refusal(400, "bad_request", message);
    stream
        .set_read_timeout(Some(READ_TIMEOUT))
        .map_err(|_| bad("socket"))?;
    let mut reader = BufReader::new(stream.try_clone().map_err(|_| bad("socket"))?);
    let mut left = MAX_HEAD_BYTES;
    let mut line = String::new();
    if read_capped_line(&mut reader, &mut line, &mut left)
        .map_err(|_| bad("unreadable request line"))?
        == 0
    {
        return Err(bad("empty request"));
    }
    let mut parts = line.split_whitespace();
    let (Some(method), Some(target), Some(version)) = (parts.next(), parts.next(), parts.next())
    else {
        return Err(bad("malformed request line"));
    };
    if !version.starts_with("HTTP/1.") {
        return Err(bad("unsupported HTTP version"));
    }
    let (method, target) = (method.to_string(), target.to_string());
    let mut headers: Vec<(String, String)> = Vec::new();
    loop {
        let mut header_line = String::new();
        if read_capped_line(&mut reader, &mut header_line, &mut left)
            .map_err(|_| bad("unreadable header"))?
            == 0
        {
            return Err(bad("truncated headers"));
        }
        let header_line = header_line.trim_end();
        if header_line.is_empty() {
            break;
        }
        if headers.len() >= MAX_HEADERS {
            return Err(bad("too many headers"));
        }
        let Some((name, value)) = header_line.split_once(':') else {
            return Err(bad("malformed header"));
        };
        headers.push((name.trim().to_ascii_lowercase(), value.trim().to_string()));
    }
    let mut request = Request {
        method,
        path: target,
        headers,
        body: Vec::new(),
    };
    precheck(&request)?;
    let headers = &request.headers;
    if headers.iter().any(|(name, _)| name == "transfer-encoding") {
        return Err(refusal(
            411,
            "length_required",
            "send Content-Length, not a chunked body",
        ));
    }
    let length = match headers.iter().find(|(name, _)| name == "content-length") {
        Some((_, value)) => value
            .parse::<usize>()
            .map_err(|_| bad("bad Content-Length"))?,
        None => 0,
    };
    if length > MAX_MESSAGE_BYTES {
        return Err(refusal(413, "too_large", "the request body is too large"));
    }
    let mut body = vec![0u8; length];
    reader
        .read_exact(&mut body)
        .map_err(|_| bad("truncated body"))?;
    request.body = body;
    Ok(request)
}
