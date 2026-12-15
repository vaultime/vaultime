// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a compositor's socket sends, each line or answer at most a set
//! length.

use std::io::{self, BufRead, BufReader, Read};

/// Reads the lines of `reader`, failing on one longer than `max` bytes.
pub(super) struct Lines<R> {
    reader: BufReader<R>,
    max: usize,
}

impl<R: Read> Lines<R> {
    pub(super) fn new(reader: R, max: usize) -> Self {
        Self {
            reader: BufReader::new(reader),
            max,
        }
    }

    /// The next line without its line break, None once the stream ended.
    /// A line cut off by the end counts as none.
    pub(super) fn next_line(&mut self) -> io::Result<Option<String>> {
        let mut line = Vec::new();
        loop {
            let buffer = self.reader.fill_buf()?;
            if buffer.is_empty() {
                return Ok(None);
            }
            let (taken, ended) = match buffer.iter().position(|&byte| byte == b'\n') {
                Some(at) => (at + 1, true),
                None => (buffer.len(), false),
            };
            line.extend_from_slice(&buffer[..taken]);
            self.reader.consume(taken);
            if line.len() - usize::from(ended) > self.max {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "the compositor sent a line longer than Vaultime reads",
                ));
            }
            if ended {
                line.pop();
                return Ok(Some(String::from_utf8_lossy(&line).into_owned()));
            }
        }
    }
}

/// All `reader` sends until it closes, failing past `max` bytes.
pub(super) fn read_to_end(reader: impl Read, max: usize) -> io::Result<Vec<u8>> {
    let mut all = Vec::new();
    let limit = u64::try_from(max).map_or(u64::MAX, |max| max.saturating_add(1));
    reader.take(limit).read_to_end(&mut all)?;
    if all.len() > max {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the compositor sent an answer longer than Vaultime reads",
        ));
    }
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_split_and_stop() {
        let mut lines = Lines::new(&b"one\ntwo\nthr"[..], 8);
        assert_eq!(lines.next_line().unwrap().as_deref(), Some("one"));
        assert_eq!(lines.next_line().unwrap().as_deref(), Some("two"));
        assert_eq!(lines.next_line().unwrap(), None, "cut off by the end");
    }

    #[test]
    fn long_line_fails() {
        let mut lines = Lines::new(&b"12345678\n123456789\n"[..], 8);
        assert_eq!(lines.next_line().unwrap().as_deref(), Some("12345678"));
        assert!(lines.next_line().is_err());
    }

    #[test]
    fn long_answer_fails() {
        assert_eq!(read_to_end(&b"12345678"[..], 8).unwrap(), b"12345678");
        assert!(read_to_end(&b"123456789"[..], 8).is_err());
    }
}
