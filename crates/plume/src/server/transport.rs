//! The messages of the client, read and written by the server's own threads:
//! `lsp-server`'s end the input at the first message they can't read, and
//! with it the server.
//!
//! A frame whose length is known but whose body is no message is reported on
//! stderr and skipped. A header that can't be read ends the input, since
//! nothing tells where the next frame starts.

use std::borrow::Cow;
use std::io::{self, BufRead, Read};
use std::thread::{self, JoinHandle};

use lsp_server::{Connection, Message};

use crate::report_error;

/// The threads that carry a [`Connection`] over stdin and stdout.
pub struct Transport {
    reader: JoinHandle<io::Result<()>>,
    writer: JoinHandle<io::Result<()>>,
}

/// The server's end of a connection over stdin and stdout.
pub fn stdio() -> (Connection, Transport) {
    let (server, client) = Connection::memory();
    let Connection { sender, receiver } = client;
    let reader = thread::spawn(move || {
        let mut input = io::stdin().lock();
        while let Some(body) = read_frame(&mut input)? {
            let message = match parse(&body) {
                Ok(message) => message,
                Err(reason) => {
                    report_error(&format!("skipped a message of the client: {reason}"));
                    continue;
                }
            };
            let last = matches!(&message, Message::Notification(n) if n.method == "exit");
            if sender.send(message).is_err() || last {
                break;
            }
        }
        Ok(())
    });
    let writer = thread::spawn(move || {
        let mut output = io::stdout().lock();
        receiver
            .into_iter()
            .try_for_each(|message| message.write(&mut output))
    });
    (server, Transport { reader, writer })
}

impl Transport {
    /// Waits until the input is read and every message written, and gives the
    /// first failure of either. The server's [`Connection`] must be dropped
    /// first: the writer ends with it.
    pub fn join(self) -> io::Result<()> {
        let joined = |thread: JoinHandle<io::Result<()>>| {
            thread
                .join()
                .unwrap_or_else(|_| Err(io::Error::other("a thread of the server panicked")))
        };
        let read = joined(self.reader);
        let written = joined(self.writer);
        read.and(written)
    }
}

/// The body of the next frame; `None` at the end of the input.
fn read_frame(input: &mut impl BufRead) -> io::Result<Option<Vec<u8>>> {
    let invalid = |reason: &str| io::Error::new(io::ErrorKind::InvalidData, reason.to_owned());
    let mut length = None;
    let mut line = String::new();
    loop {
        line.clear();
        if input.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        let Some(header) = line.strip_suffix("\r\n") else {
            return Err(invalid("a header line that doesn't end in CR LF"));
        };
        if header.is_empty() {
            break;
        }
        let Some((name, value)) = header.split_once(": ") else {
            return Err(invalid("a header line without `: `"));
        };
        if name.eq_ignore_ascii_case("Content-Length") {
            let value = value
                .parse::<u64>()
                .map_err(|_| invalid("a Content-Length that is no number"))?;
            length = Some(value);
        }
    }
    let length = length.ok_or_else(|| invalid("a header without Content-Length"))?;
    // Read as it arrives: the length is the client's word.
    let mut body = Vec::new();
    input.take(length).read_to_end(&mut body)?;
    if u64::try_from(body.len()) != Ok(length) {
        return Err(invalid("the input ends inside a message"));
    }
    Ok(Some(body))
}

/// The message `body` is, or why it is none.
fn parse(body: &[u8]) -> Result<Message, String> {
    let text = std::str::from_utf8(body).map_err(|e| e.to_string())?;
    let error = match serde_json::from_str(text) {
        Ok(message) => return Ok(message),
        Err(error) => error,
    };
    // Editors send a document's lone surrogates as they are, and no Rust
    // string holds one.
    match without_lone_surrogates(text) {
        Cow::Owned(repaired) => serde_json::from_str(&repaired).map_err(|e| e.to_string()),
        Cow::Borrowed(_) => Err(error.to_string()),
    }
}

/// The JSON `text` with each escape of a lone surrogate as that of U+FFFD,
/// which is one UTF-16 unit too, so that positions stay right.
fn without_lone_surrogates(text: &str) -> Cow<'_, str> {
    // The code unit of the `\uXXXX` escape at `at`.
    let unit = |at: usize| {
        let escape = text.get(at..at + 6)?;
        let digits = escape.strip_prefix("\\u")?;
        u16::from_str_radix(digits, 16).ok()
    };
    let mut repaired = String::new();
    let mut copied = 0;
    let mut at = 0;
    // A backslash is only ever in a string, where it starts an escape.
    while let Some(found) = text.get(at..).and_then(|rest| rest.find('\\')) {
        at += found;
        match unit(at) {
            Some(0xD800..=0xDBFF) if matches!(unit(at + 6), Some(0xDC00..=0xDFFF)) => at += 12,
            Some(0xD800..=0xDFFF) => {
                repaired.push_str(&text[copied..at]);
                repaired.push_str("\\uFFFD");
                at += 6;
                copied = at;
            }
            // The character after a backslash is part of its escape.
            _ => at += 2,
        }
    }
    if copied == 0 {
        Cow::Borrowed(text)
    } else {
        repaired.push_str(&text[copied..]);
        Cow::Owned(repaired)
    }
}

#[cfg(test)]
mod tests {
    use super::{read_frame, without_lone_surrogates};

    #[test]
    fn only_lone_surrogates_are_replaced() {
        for (text, repaired) in [
            (r"a\ud800b", r"a\uFFFDb"),
            (r"\uDC00", r"\uFFFD"),
            (r"\ud800\ud800", r"\uFFFD\uFFFD"),
            (r"\ud800\n", r"\uFFFD\n"),
            (r"\ud83d\ude00", r"\ud83d\ude00"),
            (r"\\ud800", r"\\ud800"),
            (r"\\\ud800", r"\\\uFFFD"),
            (r"\ud8", r"\ud8"),
            (r"\", r"\"),
            ("é\\", "é\\"),
        ] {
            assert_eq!(without_lone_surrogates(text), repaired, "{text}");
        }
    }

    #[test]
    fn a_frame_is_its_declared_bytes() {
        let mut input: &[u8] = b"Content-Length: 2\r\nContent-Type: x\r\n\r\nab";
        assert_eq!(read_frame(&mut input).unwrap(), Some(b"ab".to_vec()));
        assert_eq!(read_frame(&mut input).unwrap(), None);
        for broken in [
            &b"Content-Length: x\r\n\r\n"[..],
            b"Content-Length: 2\n\nab",
            b"Length\r\n\r\n",
            b"\r\n",
            b"Content-Length: 3\r\n\r\nab",
            b"Content-Length: 18446744073709551615\r\n\r\nab",
        ] {
            assert!(read_frame(&mut &*broken).is_err(), "{broken:?}");
        }
    }
}
