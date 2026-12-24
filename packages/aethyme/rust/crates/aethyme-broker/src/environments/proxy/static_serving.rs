//! Serving static files.

use super::{Head, STATIC_LIMIT, respond};
use std::io::{self, Write};
use std::net::TcpStream;
use std::path::{Component, Path, PathBuf};

pub(super) fn content_type(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
    {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" | "map" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "ico" => "image/x-icon",
        "wasm" => "application/wasm",
        "woff2" => "font/woff2",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

pub(super) fn serve_static(
    client: &mut TcpStream,
    head: &Head,
    directory: &Path,
    spa_fallback: bool,
) -> io::Result<()> {
    if head.method != "GET" && head.method != "HEAD" {
        return respond(
            client,
            "405 Method Not Allowed",
            "text/plain",
            &[("Allow", "GET, HEAD".into())],
            b"",
        );
    }
    let relative = head.path.split(['?', '#']).next().unwrap_or("/");
    let relative = Path::new(relative.trim_start_matches('/'));
    if relative
        .components()
        .any(|c| !matches!(c, Component::Normal(_)))
    {
        return respond(client, "404 Not Found", "text/plain", &[], b"not found\n");
    }
    let mut path = directory.join(relative);
    if path.is_dir() {
        path = path.join("index.html");
    }
    let found = servable(directory, &path).or_else(|| {
        // Only absent client routes may fall back. An existing but
        // ineligible path must keep its refusal.
        (spa_fallback && relative.extension().is_none() && missing_static_path(directory, &path))
            .then(|| servable(directory, &directory.join("index.html")))
            .flatten()
    });
    let Some((path, size)) = found else {
        return respond(client, "404 Not Found", "text/plain", &[], b"not found\n");
    };
    let body = std::fs::read(&path)?;
    let body: &[u8] = if head.method == "HEAD" { &[] } else { &body };
    let mut response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n",
        content_type(&path)
    )
    .into_bytes();
    response.extend_from_slice(body);
    client.write_all(&response)?;
    client.flush()
}

/// Confirm absence beneath an existing directory inside the served root.
/// Walking up also handles routes whose intermediate directories are absent;
/// a dangling link, unreadable path or an ancestor outside the root refuses.
fn missing_static_path(directory: &Path, path: &Path) -> bool {
    let Ok(root) = directory.canonicalize() else {
        return false;
    };
    let mut missing = false;
    for ancestor in path.ancestors() {
        if !ancestor.starts_with(directory) {
            return false;
        }
        match std::fs::symlink_metadata(ancestor) {
            Ok(_) => {
                return missing
                    && ancestor.canonicalize().ok().is_some_and(|resolved| {
                        resolved.starts_with(&root)
                            && std::fs::metadata(resolved).is_ok_and(|metadata| metadata.is_dir())
                    });
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => missing = true,
            Err(_) => return false,
        }
    }
    false
}

/// `path` and its size when it is a file inside `directory` (symlinks
/// resolved) small enough to serve.
fn servable(directory: &Path, path: &Path) -> Option<(PathBuf, u64)> {
    let inside = path
        .canonicalize()
        .ok()
        .zip(directory.canonicalize().ok())
        .is_some_and(|(file, root)| file.starts_with(root));
    let metadata = std::fs::metadata(path).ok()?;
    (inside && metadata.is_file() && metadata.len() <= STATIC_LIMIT)
        .then(|| (path.to_path_buf(), metadata.len()))
}
