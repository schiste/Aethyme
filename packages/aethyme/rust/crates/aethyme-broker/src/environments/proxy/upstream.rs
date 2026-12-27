//! Connecting to the upstream and relaying bytes.

use super::{FIRST_BYTE_WINDOW, Head, Upstream};
use std::io::{self, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::time::{Duration, Instant};

/// Whether a request can be sent twice: it has no body, and its method promises
/// no effect. This is the only case where a lost upstream can be hidden from the
/// client, since a server may have acted on anything else before it stopped.
fn replayable(head: &Head) -> bool {
    matches!(head.method.as_str(), "GET" | "HEAD")
        && head.header("Content-Length").is_none()
        && head.header("Transfer-Encoding").is_none()
}

/// Connect to `port` and send the request. Nothing has been sent when a connection
/// fails, so every request may try again after that. A replayable request also
/// waits for the first response byte, because a server stopped mid-request
/// resets the connection and the client would otherwise see that reset.
pub(super) fn open_upstream(port: u16, head: &Head) -> io::Result<Upstream> {
    let mut upstream = match TcpStream::connect_timeout(
        &SocketAddr::from(([127, 0, 0, 1], port)),
        Duration::from_secs(5),
    ) {
        Ok(upstream) => upstream,
        Err(error) => return Ok(Upstream::Lost(error)),
    };
    if !replayable(head) {
        upstream.write_all(&head.raw)?;
        return Ok(Upstream::Ready(upstream));
    }
    if let Err(error) = upstream.write_all(&head.raw) {
        return Ok(Upstream::Lost(error));
    }
    // Polled rather than a read timeout: macOS refuses socket options once the
    // peer has closed, even with its response waiting to be read.
    upstream.set_nonblocking(true)?;
    let deadline = Instant::now() + FIRST_BYTE_WINDOW;
    let first = loop {
        match upstream.peek(&mut [0u8; 1]) {
            Err(error)
                if error.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(2));
            }
            other => break other,
        }
    };
    upstream.set_nonblocking(false)?;
    Ok(match first {
        Ok(0) => Upstream::Lost(io::ErrorKind::UnexpectedEof.into()),
        Ok(_) => Upstream::Ready(upstream),
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => Upstream::Ready(upstream),
        Err(error) => Upstream::Lost(error),
    })
}

/// Copy bytes both ways until each side closes.
pub(super) fn splice(client: TcpStream, upstream: TcpStream) -> io::Result<()> {
    let (mut client_read, mut upstream_write) = (client.try_clone()?, upstream.try_clone()?);
    let forward = std::thread::spawn(move || {
        let copied = io::copy(&mut client_read, &mut upstream_write);
        crate::warn_unrecorded(
            "half-close the upstream",
            upstream_write.shutdown(Shutdown::Write),
        );
        copied
    });
    let (mut upstream_read, mut client_write) = (upstream, client);
    let backward = io::copy(&mut upstream_read, &mut client_write);
    crate::warn_unrecorded(
        "half-close the client",
        client_write.shutdown(Shutdown::Write),
    );
    match forward.join() {
        Ok(result) => result.map(|_| ())?,
        Err(_) => return Err(io::Error::other("proxy forward thread panicked")),
    }
    backward.map(|_| ())
}
