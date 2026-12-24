use super::*;

pub(super) fn too_large(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("{what} too large"))
}

/// One line of at most [`MAX_LINE`] bytes.
pub(super) fn read_line_capped(
    reader: &mut (impl BufRead + ?Sized),
    line: &mut String,
) -> io::Result<usize> {
    let read = (&mut *reader).take(MAX_LINE as u64 + 1).read_line(line)?;
    if read > MAX_LINE {
        return Err(too_large("an HTTP line"));
    }
    Ok(read)
}

/// A chunked transfer-encoding body.
pub(super) struct Chunked<R> {
    pub(super) inner: R,
    pub(super) left: usize,
    pub(super) done: bool,
}

impl<R: BufRead> Read for Chunked<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.done || buffer.is_empty() {
            return Ok(0);
        }
        if self.left == 0 {
            let mut line = String::new();
            read_line_capped(&mut self.inner, &mut line)?;
            let size = line.trim().split(';').next().unwrap_or_default();
            self.left = usize::from_str_radix(size, 16)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "bad chunk size"))?;
            if self.left == 0 {
                // Trailers, up to the empty line.
                for _ in 0..MAX_HEADERS {
                    let mut trailer = String::new();
                    if read_line_capped(&mut self.inner, &mut trailer)? == 0
                        || trailer.trim().is_empty()
                    {
                        break;
                    }
                }
                self.done = true;
                return Ok(0);
            }
        }
        let wanted = buffer.len().min(self.left);
        let read = self.inner.read(&mut buffer[..wanted])?;
        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "chunk cut short",
            ));
        }
        self.left -= read;
        if self.left == 0 {
            let mut end = String::new();
            read_line_capped(&mut self.inner, &mut end)?;
        }
        Ok(read)
    }
}
