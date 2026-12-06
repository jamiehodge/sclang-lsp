//! `file:` URIs to and from filesystem paths.
//!
//! `lsp-types` carries URIs as `fluent_uri`, which parses and prints them but
//! knows nothing of files. This is the conversion `url::Url::from_file_path`
//! and `to_file_path` used to do, spelled the same way wherever `fluent_uri`
//! allows: a URI built here is a key in the same map as the URIs the editor
//! sends, so a different spelling of the same path would be a different
//! document. Where `url` left `^`, `|`, `[`, `]` or `\` bare, RFC 3986 does
//! not allow them in a path, and they are encoded.

use lsp_types::Uri;
use std::path::{Path, PathBuf};
use std::str::FromStr;

/// The `file:` URI for an absolute path, or `None` for a relative one.
pub fn from_path(path: &Path) -> Option<Uri> {
    if !path.is_absolute() {
        return None;
    }
    let mut out = String::from("file://");
    #[cfg(windows)]
    windows_path(path, &mut out)?;
    #[cfg(not(windows))]
    {
        use std::os::unix::ffi::OsStrExt;
        // A Unix path is bytes. Each one is kept or percent-encoded, which is
        // also how a path that is not UTF-8 survives the round trip.
        for segment in path.as_os_str().as_bytes().split(|&b| b == b'/').skip(1) {
            out.push('/');
            encode_segment(segment, &mut out);
        }
    }
    Uri::from_str(&out).ok()
}

/// The path a `file:` URI names, or `None` for any other kind of URI.
pub fn to_path(uri: &Uri) -> Option<PathBuf> {
    if !uri
        .scheme()
        .is_some_and(|s| s.as_str().eq_ignore_ascii_case("file"))
    {
        return None;
    }
    let host = uri.authority().map_or("", |a| a.host().as_str());
    let path = decode(uri.path().as_str())?;

    #[cfg(windows)]
    {
        windows_from(host, &path)
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::ffi::OsStringExt;
        // Another machine's file is not one this one can open.
        if !(host.is_empty() || host.eq_ignore_ascii_case("localhost")) || !path.starts_with(b"/") {
            return None;
        }
        Some(PathBuf::from(std::ffi::OsString::from_vec(path)))
    }
}

/// Percent-encode one path segment: everything but RFC 3986's `pchar`
/// (letters, digits, `-._~`, `!$&'()*+,;=`, `:` and `@`).
fn encode_segment(segment: &[u8], out: &mut String) {
    for &b in segment {
        let keep = b.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=:@".contains(&b);
        if keep {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
}

/// Undo percent-encoding, or `None` if a `%` is not followed by two hex digits.
fn decode(s: &str) -> Option<Vec<u8>> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Some(out)
}

/// `C:\a\b` as `/C:/a/b`, and `\\server\share\a` as `server/share/a`.
#[cfg(windows)]
fn windows_path(path: &Path, out: &mut String) -> Option<()> {
    use std::path::{Component, Prefix};
    let mut components = path.components();
    match components.next()? {
        Component::Prefix(prefix) => match prefix.kind() {
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
                out.push('/');
                out.push(letter as char);
                out.push(':');
            }
            Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => {
                out.push_str(server.to_str()?);
                out.push('/');
                encode_segment(share.to_str()?.as_bytes(), out);
            }
            _ => return None,
        },
        _ => return None,
    }
    for component in components {
        if let Component::Normal(name) = component {
            out.push('/');
            encode_segment(name.to_str()?.as_bytes(), out);
        }
    }
    Some(())
}

#[cfg(windows)]
fn windows_from(host: &str, path: &[u8]) -> Option<PathBuf> {
    let path = String::from_utf8(path.to_vec()).ok()?;
    let mut out = String::new();
    if host.is_empty() || host.eq_ignore_ascii_case("localhost") {
        // `/C:/a` or `/c:/a`: a drive letter, then the rest.
        let rest = path.strip_prefix('/')?;
        let mut chars = rest.chars();
        let letter = chars.next()?;
        if !letter.is_ascii_alphabetic() || chars.next()? != ':' {
            return None;
        }
        out.push(letter);
        out.push(':');
        out.push_str(&rest[2..]);
        if out.len() == 2 {
            out.push('\\');
        }
    } else {
        out.push_str(r"\\");
        out.push_str(host);
        out.push_str(&path);
    }
    Some(PathBuf::from(out.replace('/', "\\")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(windows))]
    #[test]
    fn a_path_round_trips_and_is_spelled_as_url_spelled_it() {
        let cases = [
            ("/a/b.sc", "file:///a/b.sc"),
            ("/with space/Ü.scd", "file:///with%20space/%C3%9C.scd"),
            (
                "/odd/#?%{}`<>\".sc",
                "file:///odd/%23%3F%25%7B%7D%60%3C%3E%22.sc",
            ),
            (
                "/keep/~!$&'()*+,;=:@-_.sc",
                "file:///keep/~!$&'()*+,;=:@-_.sc",
            ),
            ("/more/^|[]\\.sc", "file:///more/%5E%7C%5B%5D%5C.sc"),
        ];
        for (path, uri) in cases {
            let made = from_path(Path::new(path)).expect("an absolute path");
            assert_eq!(made.as_str(), uri);
            assert_eq!(to_path(&made).as_deref(), Some(Path::new(path)));
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn a_path_that_is_not_utf8_round_trips() {
        use std::os::unix::ffi::OsStrExt;
        let path = Path::new(std::ffi::OsStr::from_bytes(b"/latin1/\xE9t\xE9.sc"));
        let uri = from_path(path).unwrap();
        assert_eq!(uri.as_str(), "file:///latin1/%E9t%E9.sc");
        assert_eq!(to_path(&uri).as_deref(), Some(path));
    }

    #[test]
    fn only_local_file_uris_are_paths() {
        for uri in ["untitled:Untitled-1", "https://example.com/a.sc"] {
            assert_eq!(to_path(&Uri::from_str(uri).unwrap()), None, "{uri}");
        }
        assert!(from_path(Path::new("relative/a.sc")).is_none());
    }

    #[cfg(not(windows))]
    #[test]
    fn another_machines_file_is_not_a_path() {
        let uri = Uri::from_str("file://other-host/a.sc").unwrap();
        assert_eq!(to_path(&uri), None);
    }

    #[cfg(windows)]
    #[test]
    fn a_windows_path_round_trips() {
        let cases = [
            (r"C:\a\b.sc", "file:///C:/a/b.sc"),
            (r"C:\with space\Ü.scd", "file:///C:/with%20space/%C3%9C.scd"),
            (r"\\server\share\a.sc", "file://server/share/a.sc"),
        ];
        for (path, uri) in cases {
            let made = from_path(Path::new(path)).expect("an absolute path");
            assert_eq!(made.as_str(), uri);
            assert_eq!(to_path(&made).as_deref(), Some(Path::new(path)));
        }
    }

    #[cfg(windows)]
    #[test]
    fn vs_codes_windows_spelling_decodes_too() {
        // A lower-case drive and an encoded colon: how VS Code sends them.
        let uri = Uri::from_str("file:///c%3A/Users/me/a.sc").unwrap();
        assert_eq!(
            to_path(&uri).as_deref(),
            Some(Path::new(r"c:\Users\me\a.sc"))
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn an_editors_spelling_decodes_too() {
        // VS Code encodes more than it must; decoding takes either.
        let uri = Uri::from_str("file:///Users/me/My%20Quarks/A%2Esc").unwrap();
        assert_eq!(
            to_path(&uri).as_deref(),
            Some(Path::new("/Users/me/My Quarks/A.sc"))
        );
    }
}
