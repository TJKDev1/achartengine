//! Reading one message line with a cap on its length.

use std::fmt;
use std::io::{self, BufRead, Read};

/// The longest request line a host reads, in bytes without the `\n`: 1 MiB (ADR 0074).
pub const MAX_REQUEST_LINE: usize = 1 << 20;

/// The longest answer line a client reads, in bytes without the `\n`: 16 MiB (ADR 0074).
///
/// The host pages its answers to keep each under 4 MiB, so a longer line means the other end
/// isn't a well-behaved host, and reading on would let it fill the client's memory.
pub const MAX_ANSWER_LINE: usize = 16 << 20;

/// Reads one line of at most `max_len` bytes, not counting its `\n`, and returns it without
/// the `\n`.
///
/// Returns `None` if the other end closed the connection before sending a byte. It reads no more than `max_len + 1` bytes, so a peer can't make it buffer more. After an
/// error the stream may be in the middle of a line, so the caller should close it.
///
/// # Errors
///
/// [`LineError::TooLong`] for a line over `max_len` bytes, [`LineError::Truncated`] if the
/// stream ends inside a line, [`LineError::NotUtf8`] for a line that isn't UTF-8, and
/// [`LineError::Io`] if reading fails.
pub fn read_line(reader: &mut impl BufRead, max_len: usize) -> Result<Option<String>, LineError> {
    let limit = u64::try_from(max_len).map_or(u64::MAX, |max| max.saturating_add(1));
    let mut bytes = Vec::new();
    reader.take(limit).read_until(b'\n', &mut bytes)?;
    if bytes.is_empty() {
        return Ok(None);
    }
    // At most `max_len + 1` bytes were read, so a full buffer without a `\n` is a line over the
    // cap, and a shorter one means the stream ended.
    if bytes.last() != Some(&b'\n') {
        return Err(if bytes.len() > max_len {
            LineError::TooLong
        } else {
            LineError::Truncated
        });
    }
    bytes.pop();
    let line = String::from_utf8(bytes).ok().ok_or(LineError::NotUtf8)?;
    Ok(Some(line))
}

/// Why [`read_line`] couldn't read a line.
#[derive(Debug)]
pub enum LineError {
    /// The line is longer than the cap.
    TooLong,
    /// The stream ended inside a line.
    Truncated,
    /// The line isn't UTF-8.
    NotUtf8,
    /// Reading failed.
    Io(io::Error),
}

impl From<io::Error> for LineError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl fmt::Display for LineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLong => f.write_str("the line is longer than allowed"),
            Self::Truncated => f.write_str("the connection closed inside a line"),
            Self::NotUtf8 => f.write_str("the line isn't UTF-8"),
            Self::Io(error) => write!(f, "reading failed: {error}"),
        }
    }
}

impl std::error::Error for LineError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::TooLong | Self::Truncated | Self::NotUtf8 => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    fn read(bytes: &[u8], max_len: usize) -> Result<Option<String>, LineError> {
        read_line(&mut Cursor::new(bytes), max_len)
    }

    #[test]
    fn reads_lines_in_turn_without_the_newline() {
        let mut reader = Cursor::new(b"{\"id\":1}\n{\"id\":2}\n".as_slice());
        let first = read_line(&mut reader, 100).unwrap();
        let second = read_line(&mut reader, 100).unwrap();
        let end = read_line(&mut reader, 100).unwrap();
        assert_eq!(first.as_deref(), Some("{\"id\":1}"), "first line");
        assert_eq!(second.as_deref(), Some("{\"id\":2}"), "second line");
        assert_eq!(end, None, "closed after the last line");
    }

    #[test]
    fn a_line_of_exactly_the_cap_is_read() {
        let mut bytes = vec![b'x'; 8];
        bytes.push(b'\n');
        assert_eq!(
            read(&bytes, 8).unwrap().map(|line| line.len()),
            Some(8),
            "8 bytes under a cap of 8"
        );
    }

    #[test]
    fn a_line_over_the_cap_is_refused() {
        let mut bytes = vec![b'x'; 9];
        bytes.push(b'\n');
        assert!(
            matches!(read(&bytes, 8), Err(LineError::TooLong)),
            "9 bytes under a cap of 8"
        );
    }

    #[test]
    fn the_answer_cap_is_16_mib() {
        let mut at_cap = vec![b' '; MAX_ANSWER_LINE];
        at_cap.push(b'\n');
        assert!(
            matches!(read(&at_cap, MAX_ANSWER_LINE), Ok(Some(line)) if line.len() == MAX_ANSWER_LINE),
            "a 16 MiB line is read"
        );
        let mut over = vec![b' '; MAX_ANSWER_LINE + 1];
        over.push(b'\n');
        assert!(
            matches!(read(&over, MAX_ANSWER_LINE), Err(LineError::TooLong)),
            "a line one byte over 16 MiB is refused"
        );
        assert_eq!(MAX_ANSWER_LINE, 16 * 1024 * 1024, "16 MiB");
        assert_eq!(MAX_REQUEST_LINE, 1024 * 1024, "1 MiB");
    }

    #[test]
    fn a_stream_that_ends_inside_a_line_is_truncated() {
        assert!(
            matches!(read(b"{\"id\"", 100), Err(LineError::Truncated)),
            "no newline before the end"
        );
        assert!(
            matches!(read(b"12345678", 8), Err(LineError::Truncated)),
            "ends at exactly the cap without a newline"
        );
    }

    #[test]
    fn a_line_that_isnt_utf8_is_refused() {
        assert!(
            matches!(read(b"\xff\n", 8), Err(LineError::NotUtf8)),
            "invalid UTF-8"
        );
    }

    #[test]
    fn errors_say_what_failed_and_keep_their_cause() {
        use std::error::Error as _;

        let cases = [
            (LineError::TooLong, "the line is longer than allowed", false),
            (
                LineError::Truncated,
                "the connection closed inside a line",
                false,
            ),
            (LineError::NotUtf8, "the line isn't UTF-8", false),
            (
                LineError::Io(io::Error::from(io::ErrorKind::BrokenPipe)),
                "reading failed: ",
                true,
            ),
        ];
        for (error, message, has_source) in cases {
            assert!(
                error.to_string().starts_with(message),
                "`{error}` should start with `{message}`"
            );
            assert_eq!(error.source().is_some(), has_source, "source of {error}");
        }
    }
}
