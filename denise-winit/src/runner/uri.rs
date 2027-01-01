//! Files as the addresses that programs hand each other.

use std::path::{Path, PathBuf};

/// The address of a file, and `None` of one that has none: one whose name is
/// not text, on Windows.
pub(super) fn of(path: &Path) -> Option<String> {
    #[cfg(unix)]
    let said = {
        use std::os::unix::ffi::OsStrExt as _;
        encoded("file://", path.as_os_str().as_bytes())
    };
    #[cfg(not(unix))]
    let said = of_windows(path.to_str()?);
    Some(said)
}

/// The file at an address, if it is on this computer.
pub(super) fn path(uri: &[u8]) -> Option<PathBuf> {
    let path = uri.strip_prefix(b"file://")?;
    #[cfg(unix)]
    let path: PathBuf = {
        use std::os::unix::ffi::OsStringExt as _;
        let path = path.strip_prefix(b"localhost").unwrap_or(path);
        path.starts_with(b"/").then_some(())?;
        std::ffi::OsString::from_vec(decoded(path)).into()
    };
    #[cfg(not(unix))]
    let path: PathBuf = windows(path)?.into();
    // A folder's may end in a slash.
    Some(path.components().collect())
}

/// `C:\a b` is `file:///C%3A/a%20b`, and `\\there\b` is `file://there/b`.
#[cfg(any(not(unix), test))]
fn of_windows(path: &str) -> String {
    let path = match path.strip_prefix(r"\\?\UNC\") {
        Some(there) => format!(r"\\{there}"),
        None => path.strip_prefix(r"\\?\").unwrap_or(path).into(),
    };
    let path = path.replace('\\', "/");
    match path.strip_prefix("//") {
        Some(there) => encoded("file://", there.as_bytes()),
        None => encoded("file:///", path.as_bytes()),
    }
}

/// The other way, without the `file://`.
#[cfg(any(not(unix), test))]
fn windows(uri: &[u8]) -> Option<String> {
    let path = String::from_utf8(decoded(uri)).ok()?.replace('/', "\\");
    Some(match path.strip_prefix('\\') {
        // The drive itself, and not wherever a program last was on it.
        Some(drive) if drive.len() == 2 => format!("{drive}\\"),
        Some(here) => here.into(),
        None => format!(r"\\{path}"),
    })
}

fn encoded(start: &str, path: &[u8]) -> String {
    let mut uri = start.to_owned();
    for &byte in path {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'-' | b'.' | b'_' | b'~' => {
                uri.push(byte.into());
            }
            _ => uri += &format!("%{byte:02X}"),
        }
    }
    uri
}

fn decoded(path: &[u8]) -> Vec<u8> {
    let hex = |at: usize| (*path.get(at)? as char).to_digit(16).map(|d| d as u8);
    let (mut out, mut at) = (Vec::with_capacity(path.len()), 0);
    while at < path.len() {
        match (path[at], hex(at + 1), hex(at + 2)) {
            (b'%', Some(high), Some(low)) => {
                out.push(high << 4 | low);
                at += 3;
            }
            (byte, ..) => {
                out.push(byte);
                at += 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_windows_path_comes_back_as_it_was() {
        let both = |path: &str| {
            let uri = of_windows(path);
            (uri.clone(), windows(&uri.as_bytes()["file://".len()..]))
        };
        let same = |path: &str, uri: &str| {
            assert_eq!(both(path), (uri.into(), Some(path.into())));
        };
        same(r"C:\a b\å%20#.txt", "file:///C%3A/a%20b/%C3%A5%2520%23.txt");
        same(r"\\there\b\c", "file://there/b/c");
        assert_eq!(both(r"\\?\C:\a").1.as_deref(), Some(r"C:\a"));
        assert_eq!(both(r"\\?\UNC\there\b").1.as_deref(), Some(r"\\there\b"));
        // As winit has it.
        assert_eq!(windows(b"/C:/a").as_deref(), Some(r"C:\a"));
        assert_eq!(windows(b"/C:").as_deref(), Some(r"C:\"));
    }
}
