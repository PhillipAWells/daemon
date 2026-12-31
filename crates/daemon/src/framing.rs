//! Splits a byte stream on LF only, never holding more than the limit of a line.

use crate::protocol::FrameError;

/// What happens to a line that is longer than the limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Overflow {
    /// The line is rejected.
    Fail,
    /// The start of the line is delivered and the rest dropped.
    Truncate,
}

pub(crate) struct LineSplitter {
    max_bytes: usize,
    overflow: Overflow,
    pending: Vec<u8>,
}

impl LineSplitter {
    pub(crate) fn new(max_bytes: usize, overflow: Overflow) -> Self {
        Self {
            max_bytes,
            overflow,
            pending: Vec::new(),
        }
    }

    /// Takes the next non-empty line out of `input`. `Ok(None)` means that all of `input` was
    /// consumed without completing one.
    pub(crate) fn next_line(&mut self, input: &mut &[u8]) -> Result<Option<Vec<u8>>, FrameError> {
        while !input.is_empty() {
            let end = input.iter().position(|&byte| byte == b'\n');
            let length = end.unwrap_or(input.len());
            let room = self.max_bytes.saturating_sub(self.pending.len());
            if length > room && self.overflow == Overflow::Fail {
                self.pending = Vec::new();
                return Err(FrameError::FrameTooLarge);
            }
            self.pending
                .extend_from_slice(input.get(..length.min(room)).unwrap_or_default());
            let consumed = end.map_or(input.len(), |end| end + 1);
            *input = input.get(consumed..).unwrap_or_default();
            if end.is_some()
                && let Some(line) = self.flush()
            {
                return Ok(Some(line));
            }
        }
        Ok(None)
    }

    /// Delivers a last line that has no LF. Protocol streams discard it instead.
    pub(crate) fn flush(&mut self) -> Option<Vec<u8>> {
        let mut line = std::mem::take(&mut self.pending);
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        (!line.is_empty()).then_some(line)
    }
}
