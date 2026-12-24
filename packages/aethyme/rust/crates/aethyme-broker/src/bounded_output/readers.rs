//! Reader threads and log tails.

use super::*;

pub(super) fn spawn_reader<R>(
    mut stream: R,
    done: mpsc::Sender<()>,
) -> JoinHandle<io::Result<Vec<u8>>>
where
    R: Read + Send + 'static,
{
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let result = stream.read_to_end(&mut bytes).map(|_| bytes);
        let _ = done.send(());
        result
    })
}

pub(super) fn join_reader(reader: JoinHandle<io::Result<Vec<u8>>>) -> io::Result<Vec<u8>> {
    reader
        .join()
        .map_err(|_| io::Error::other("child output reader panicked"))?
}

/// Keep the last nonempty lines in display order. Visit only the suffix
/// needed for the result, even if a command emitted a very large log.
pub(crate) fn tail_lines(text: &str, limit: usize) -> Vec<String> {
    let mut lines: Vec<_> = text
        .lines()
        .rev()
        .map(str::trim_end)
        .filter(|line| !line.is_empty())
        .take(limit)
        .map(str::to_owned)
        .collect();
    lines.reverse();
    lines
}
