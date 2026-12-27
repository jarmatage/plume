//! Document URIs: the path a `file` URI names.

use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use lsp_types::Uri;
use plume_analysis::normalize_path;
use serde_json::Value;

/// The absolute, normalized path a `file` URI names: `file:///a%20b/c.tcl`
/// is `/a b/c.tcl`, and so is `file:/a%20b/c.tcl`, which has no authority.
/// An authority must be empty or `localhost`, a query or fragment is
/// dropped, and `%XX` escapes are decoded (a malformed one is kept as
/// written). `None` for any other scheme (`untitled:`) and for a `file` URI
/// on another host or without an absolute path.
///
/// Paths are Unix-style: no drive letters.
pub fn file_path(uri: &str) -> Option<PathBuf> {
    // The scheme is case-insensitive.
    if !is_file(uri) {
        return None;
    }
    let rest = &uri[5..];
    let path = match rest.strip_prefix("//") {
        Some(rest) => {
            let (authority, path) = rest.split_at(rest.find('/')?);
            if !(authority.is_empty() || authority.eq_ignore_ascii_case("localhost")) {
                return None;
            }
            path
        }
        None => rest,
    };
    if !path.starts_with('/') {
        return None;
    }
    let path = path.split(['?', '#']).next().unwrap_or(path);
    Some(normalize_path(Path::new(&os_string(percent_decode(path)))))
}

/// Percent-encodes each `file` `uri` of a message's `params` that isn't a
/// URI: a client that leaves a space, a `[` or a non-ASCII character as it is would
/// else have the whole message dropped. The encoded form is the document's
/// URI from then on.
pub fn repair(params: &mut Value) {
    match params {
        Value::Object(fields) => {
            for (key, value) in fields {
                match value {
                    Value::String(uri)
                        if key == "uri" && is_file(uri) && Uri::from_str(uri).is_err() =>
                    {
                        *uri = encode_invalid(uri);
                    }
                    _ => repair(value),
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(repair),
        _ => {}
    }
}

/// Whether `uri` has the scheme `file`, which is case-insensitive.
fn is_file(uri: &str) -> bool {
    uri.get(..5)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("file:"))
}

/// `uri` with each byte that can't stand in a URI's path as `%XX`; an
/// escape that is one already is kept.
fn encode_invalid(uri: &str) -> String {
    let bytes = uri.as_bytes();
    let mut out = String::with_capacity(uri.len());
    for (at, &byte) in bytes.iter().enumerate() {
        let escape = byte == b'%'
            && bytes
                .get(at + 1..at + 3)
                .is_some_and(|digits| digits.iter().all(u8::is_ascii_hexdigit));
        if escape || byte.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=:@/?#".contains(&byte) {
            out.push(char::from(byte));
        } else {
            // Writing to a `String` cannot fail.
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// The `file` URI of an absolute path: `file://` and the path with every
/// byte outside `A-Za-z0-9-._~/` as `%XX`, the inverse of [`file_path`].
/// `None` for a path that isn't UTF-8 or isn't absolute.
pub fn file_uri(path: &Path) -> Option<Uri> {
    let text = path.to_str()?;
    if !text.starts_with('/') {
        return None;
    }
    let mut uri = String::from("file://");
    for &byte in text.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'/') {
            uri.push(char::from(byte));
        } else {
            // Writing to a `String` cannot fail.
            let _ = write!(uri, "%{byte:02X}");
        }
    }
    Uri::from_str(&uri).ok()
}

/// `text` with each `%XX` replaced by the byte it names.
fn percent_decode(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let hex = |at: usize| {
        bytes
            .get(at)
            .and_then(|&b| char::from(b).to_digit(16))
            .and_then(|digit| u8::try_from(digit).ok())
    };
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        if byte == b'%'
            && let (Some(high), Some(low)) = (hex(at + 1), hex(at + 2))
        {
            out.push(high * 16 + low);
            at += 3;
        } else {
            out.push(byte);
            at += 1;
        }
    }
    out
}

/// The bytes as a file name: as they are on Unix, where a name need not be
/// UTF-8, and decoded lossily elsewhere.
fn os_string(bytes: Vec<u8>) -> std::ffi::OsString {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        std::ffi::OsString::from_vec(bytes)
    }
    #[cfg(not(unix))]
    {
        String::from_utf8_lossy(&bytes).into_owned().into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_uris_are_paths() {
        let rows: &[(&str, Option<&str>)] = &[
            ("file:///a/b.tcl", Some("/a/b.tcl")),
            ("file:///a%20b/c.tcl", Some("/a b/c.tcl")),
            ("file://localhost/x.tcl", Some("/x.tcl")),
            ("FILE://LOCALHOST/x.tcl", Some("/x.tcl")),
            // Percent-encoded UTF-8, in either case.
            ("file:///caf%C3%A9/%f0%9f%98%80.tcl", Some("/café/😀.tcl")),
            ("file:///a/../b.tcl", Some("/b.tcl")),
            ("file:///a/./b//c.tcl", Some("/a/b/c.tcl")),
            ("file:///a/b.tcl?x=1#frag", Some("/a/b.tcl")),
            // An escaped `#` or `?` is part of the name.
            ("file:///a/b%23c%3Fd.tcl", Some("/a/b#c?d.tcl")),
            // A malformed escape is kept.
            ("file:///a/100%.tcl", Some("/a/100%.tcl")),
            ("file:///a/%zz.tcl", Some("/a/%zz.tcl")),
            ("file:///a/%4", Some("/a/%4")),
            ("file:///", Some("/")),
            ("untitled:Untitled-1", None),
            ("file://otherhost/x.tcl", None),
            ("file://", None),
            // No authority at all (RFC 8089), as Java's `File.toURI` writes.
            ("file:/a/b.tcl", Some("/a/b.tcl")),
            ("FILE:/a%20b/../c.tcl", Some("/c.tcl")),
            ("file:a/b.tcl", None),
            ("file:", None),
            ("https://example.com/a.tcl", None),
            ("", None),
            ("fil", None),
            // A multi-byte char where the scheme would end.
            ("fil€/a.tcl", None),
            ("file:/é/a.tcl", Some("/é/a.tcl")),
        ];
        for (uri, path) in rows {
            assert_eq!(file_path(uri), path.map(PathBuf::from), "{uri}");
        }
    }

    #[test]
    fn a_path_is_a_uri_and_back() {
        let rows = [
            ("/a/b.tcl", "file:///a/b.tcl"),
            ("/a b/c.tcl", "file:///a%20b/c.tcl"),
            ("/100%/x#y?z.tcl", "file:///100%25/x%23y%3Fz.tcl"),
            ("/café/😀.tcl", "file:///caf%C3%A9/%F0%9F%98%80.tcl"),
            ("/a/b-c_d.e~f/g.tcl", "file:///a/b-c_d.e~f/g.tcl"),
            ("/", "file:///"),
        ];
        for (path, uri) in rows {
            let made = file_uri(Path::new(path)).unwrap();
            assert_eq!(made.as_str(), uri);
            assert_eq!(file_path(made.as_str()), Some(PathBuf::from(path)));
        }
        assert!(file_uri(Path::new("relative.tcl")).is_none());
    }

    #[test]
    fn only_a_uri_that_is_none_is_encoded() {
        let mut params = serde_json::json!({
            "textDocument": {"uri": "file:///a b/[1]é%20%.tcl", "text": "a b"},
            "changes": [{"uri": "file:///ok%20[.tcl"}, {"uri": "file:///ok.tcl"}],
            "other": "a b",
            "more": {"uri": "not a uri"},
        });
        repair(&mut params);
        assert_eq!(
            params,
            serde_json::json!({
                "textDocument": {"uri": "file:///a%20b/%5B1%5D%C3%A9%20%25.tcl", "text": "a b"},
                "changes": [{"uri": "file:///ok%20%5B.tcl"}, {"uri": "file:///ok.tcl"}],
                "other": "a b",
                "more": {"uri": "not a uri"},
            })
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_path_that_is_not_utf8_has_no_uri() {
        use std::os::unix::ffi::OsStrExt;
        let path = Path::new(std::ffi::OsStr::from_bytes(b"/a/\xff.tcl"));
        assert!(file_uri(path).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn a_name_that_is_not_utf8_is_kept() {
        use std::os::unix::ffi::OsStrExt;
        let path = file_path("file:///a/%FF.tcl").unwrap();
        assert_eq!(path.as_os_str().as_bytes(), b"/a/\xff.tcl");
    }
}
