use std::io::{self, BufRead, BufReader, Write};
use std::process::Child;
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};

use serde_json::Value;

use super::super::jsonrpc::{self, Kind};
use super::slots::Slots;

struct Frame {
    client: bool,
    line: io::Result<Option<Vec<u8>>>,
}

fn read(mut source: impl BufRead, client: bool, tx: SyncSender<Frame>) {
    loop {
        let line = jsonrpc::read_message(&mut source);
        let done = !matches!(line, Ok(Some(_)));
        if tx.send(Frame { client, line }).is_err() || done {
            return;
        }
    }
}

pub(super) fn pump(child: &mut Child, slots: &mut Slots) -> io::Result<()> {
    let (tx, rx) = mpsc::sync_channel(4);
    let server = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("missing stdout"))?;
    let input = child
        .stdin
        .as_mut()
        .ok_or_else(|| io::Error::other("missing stdin"))?;
    let client = tx.clone();
    std::thread::Builder::new().spawn(move || read(io::stdin().lock(), true, client))?;
    std::thread::Builder::new().spawn(move || read(BufReader::new(server), false, tx))?;
    let mut output = io::stdout();
    loop {
        slots.expire();
        let frame = match slots.deadline {
            Some(when) => match rx
                .recv_timeout(when.saturating_duration_since(std::time::Instant::now()))
            {
                Ok(frame) => frame,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return Err(io::ErrorKind::BrokenPipe.into()),
            },
            None => rx.recv().map_err(|_| io::ErrorKind::BrokenPipe)?,
        };
        let Some(line) = frame.line? else {
            return if frame.client {
                Ok(())
            } else {
                Err(io::Error::other("DevTools server exited"))
            };
        };
        forward(frame.client, line, slots, input, &mut output)?;
    }
}

pub(super) fn forward<'a>(
    client: bool,
    mut line: Vec<u8>,
    slots: &mut Slots,
    server: &'a mut dyn Write,
    output: &'a mut dyn Write,
) -> io::Result<()> {
    let message: Value = serde_json::from_slice(&line)?;
    let kind = jsonrpc::kind(&message);
    if client && message["method"] == "tools/call" {
        if kind != Kind::Request {
            return Err(io::Error::other("missing tool request id"));
        }
        if !slots.admit(message["id"].to_string())? {
            let error = jsonrpc::retryable_error(
                message["id"].clone(),
                "Headless browser capacity is busy. Retry after an idle browser closes or memory pressure drops.",
            );
            output.write_all(&jsonrpc::encode(&error))?;
            return output.flush();
        }
    } else if !client && kind == Kind::Response {
        slots.answered(&message["id"].to_string());
    }
    let destination = if client { server } else { output };
    line.push(b'\n');
    destination.write_all(&line)?;
    destination.flush()
}
