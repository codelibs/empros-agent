// Copyright 2026 the CodeLibs Project and the Others.
// SPDX-License-Identifier: Apache-2.0

//! Path and URL strings.

use std::path::Path;

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};

/// Characters a path keeps in a `file:` URL, as `java.net.URI` does.
const FILE_URL: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'!')
    .remove(b'~')
    .remove(b'*')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')')
    .remove(b',')
    .remove(b';')
    .remove(b':')
    .remove(b'$')
    .remove(b'&')
    .remove(b'+')
    .remove(b'=')
    .remove(b'@')
    .remove(b'/');

/// Path as a `/` separated string without a trailing separator, or `None` if it is not UTF-8.
pub fn slash(path: &Path) -> Option<String> {
    let path = path.to_str()?;
    let mut path = if cfg!(windows) {
        path.replace('\\', "/")
    } else {
        path.to_string()
    };
    // The separator of a root directory stays.
    while path.len() > 1 && path.ends_with('/') && !(cfg!(windows) && path.ends_with(":/")) {
        path.pop();
    }
    Some(path)
}

/// Replaces the watched root of `path` with `prefix`. Only `file:` URLs are percent-encoded.
pub fn to_url(prefix: Option<&str>, root: &str, path: &str) -> String {
    let Some(prefix) = prefix else {
        return path.to_string();
    };
    let relative = path
        .strip_prefix(root)
        .unwrap_or(path)
        .trim_start_matches('/');
    let mut url = prefix.to_string();
    if !url.ends_with('/') {
        url.push('/');
    }
    if prefix.starts_with("file:") {
        url.extend(utf8_percent_encode(relative, FILE_URL));
    } else {
        url.push_str(relative);
    }
    url
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_mapping() {
        let f = to_url;
        assert_eq!(f(None, "/w", "/w/a b.txt"), "/w/a b.txt");
        for prefix in ["smb://fs/share/", "smb://fs/share"] {
            assert_eq!(
                f(Some(prefix), "D:/share", "D:/share/報告 2026.txt"),
                "smb://fs/share/報告 2026.txt"
            );
        }
        assert_eq!(
            f(
                Some("file:///D:/share/"),
                "D:/share",
                "D:/share/a b#[1]%.txt"
            ),
            "file:///D:/share/a%20b%23%5B1%5D%25.txt"
        );
        assert_eq!(
            f(Some("file:///s/"), "/w", "/w/報/"),
            "file:///s/%E5%A0%B1/"
        );
        assert_eq!(
            f(Some("file:///s/"), "/w", "/w/a,;&()+=@!'~$.txt"),
            "file:///s/a,;&()+=@!'~$.txt"
        );
    }

    #[test]
    fn url_mapping_with_a_root_that_ends_with_a_slash() {
        assert_eq!(
            to_url(Some("smb://fs/d/"), "D:/", "D:/a.txt"),
            "smb://fs/d/a.txt"
        );
        assert_eq!(to_url(Some("smb://fs/r/"), "/", "/a/b"), "smb://fs/r/a/b");
    }

    #[test]
    fn slash_drops_the_trailing_separator() {
        assert_eq!(slash(Path::new("/w/")).unwrap(), "/w");
        assert_eq!(slash(Path::new("/")).unwrap(), "/");
    }

    #[cfg(windows)]
    #[test]
    fn slash_converts_backslashes() {
        assert_eq!(slash(Path::new(r"D:\share\a")).unwrap(), "D:/share/a");
        assert_eq!(slash(Path::new(r"D:\")).unwrap(), "D:/");
    }

    #[cfg(unix)]
    #[test]
    fn slash_keeps_backslashes_in_names() {
        assert_eq!(slash(Path::new(r"/w/a\b")).unwrap(), r"/w/a\b");
    }
}
