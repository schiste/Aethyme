//! Reading the fields of an encoded response.

use super::*;

impl ResponseReader<'_> {
    pub(super) fn u32(&mut self) -> Result<u32, ResolutionError> {
        Ok(u32::from_be_bytes(
            self.take(4)?.try_into().expect("four bytes"),
        ))
    }

    pub(super) fn u64(&mut self) -> Result<u64, ResolutionError> {
        Ok(u64::from_be_bytes(
            self.take(8)?.try_into().expect("eight bytes"),
        ))
    }

    pub(super) fn bytes(&mut self) -> Result<Vec<u8>, ResolutionError> {
        let length =
            usize::try_from(self.u64()?).map_err(|_| invalid("response field is too large"))?;
        Ok(self.take(length)?.to_vec())
    }

    pub(super) fn string(&mut self) -> Result<String, ResolutionError> {
        String::from_utf8(self.bytes()?).map_err(|_| invalid("response string is not UTF-8"))
    }
}
