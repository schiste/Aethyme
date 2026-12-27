//! Directory frames, streams and the deadline.

use super::*;

impl TreeScanner {
    pub(super) fn check_deadline(&self, path: &Path) -> Result<(), HostResourceError> {
        if Instant::now() >= self.deadline {
            return Err(super::super::scan_refusal(&format!(
                "inventory exceeded its bounded deadline at {}",
                path.display()
            )));
        }
        Ok(())
    }
}

pub(super) struct DirectoryFrame {
    pub(super) fd: OwnedFd,
    pub(super) stream: Option<DirectoryStream>,
    pub(super) path: PathBuf,
    pub(super) depth: usize,
    pub(super) initial_stat: libc::stat,
    pub(super) names: BinaryHeap<Reverse<Vec<u8>>>,
    pub(super) enumerated: bool,
}

impl DirectoryFrame {
    pub(super) fn next_name(&mut self) -> Result<Option<Vec<u8>>, HostResourceError> {
        let stream = self
            .stream
            .as_ref()
            .expect("an unenumerated frame owns its directory stream");
        super::super::set_errno(0);
        // SAFETY: the frame uniquely owns this DIR pointer and the stream
        // remains live until enumeration completes.
        let entry = unsafe { libc::readdir(stream.0) };
        if entry.is_null() {
            if super::super::get_errno() != 0 {
                return Err(super::super::io_failure(&self.path));
            }
            return Ok(None);
        }
        // SAFETY: `readdir` returned a live entry whose `d_name` remains
        // valid until the next call on this stream.
        let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
        Ok(Some(name.to_vec()))
    }
}

pub(super) struct DirectoryStream(pub(super) *mut libc::DIR);

impl Drop for DirectoryStream {
    fn drop(&mut self) {
        // SAFETY: this wrapper uniquely owns the non-null DIR pointer.
        unsafe {
            libc::closedir(self.0);
        }
    }
}
