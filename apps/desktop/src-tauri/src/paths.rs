// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Paths as text, compared the way the file system of this platform does.

use std::borrow::Cow;
use std::sync::OnceLock;

/// Last path segment, splitting on both separators so Windows paths parse on any OS.
pub(crate) fn file_name(path: &str) -> Option<&str> {
    path.rsplit(['/', '\\']).find(|segment| !segment.is_empty())
}

/// Comparison key for executable paths. On Windows it ignores case and the
/// `\\?\` resolved paths start with, and collapses separators, so
/// `C:/Games//x.exe` equals `c:\games\X.EXE`, and `\\?\UNC\nas\games\x.exe`
/// the `\\nas\games\x.exe` a program on a mapped drive runs as.
#[cfg(windows)]
pub fn path_key(path: &str) -> String {
    let path = path
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| path.strip_prefix(r"\\?\"))
        .unwrap_or(path);
    path.split(['/', '\\'])
        .filter(|segment| !segment.is_empty())
        .collect::<Vec<_>>()
        .join("\\")
        .to_lowercase()
}

/// Comparison key for executable paths. Unix paths are compared as is.
#[cfg(not(windows))]
pub fn path_key(path: &str) -> String {
    path.to_owned()
}

/// `path_key` of a folder or a program without a separator at its end, so a
/// folder named with one is the folder named without.
pub(crate) fn folder_key(path: &str) -> String {
    path_key(path.trim())
        .trim_end_matches(['/', '\\'])
        .to_owned()
}

/// `text` with the player's home folder written as `~`, so a log the player
/// shares names no account, whatever path a line holds.
pub(crate) fn without_home(text: &str) -> Cow<'_, str> {
    static HOME: OnceLock<Option<String>> = OnceLock::new();
    let home = HOME.get_or_init(|| {
        dirs::home_dir()
            .map(|home| {
                home.to_string_lossy()
                    .trim_end_matches(['/', '\\'])
                    .to_owned()
            })
            .filter(|home| !home.is_empty())
    });
    match home {
        Some(home) => home_replaced(text, home),
        None => Cow::Borrowed(text),
    }
}

/// `text` with every spelling of `home` written as `~`: with either
/// separator, on Windows in any case, and only where the folder's name ends,
/// so the home of Kim leaves the folder of Kimberly as it is.
fn home_replaced<'a>(text: &'a str, home: &str) -> Cow<'a, str> {
    // Each change keeps every byte where it was, so the places match.
    let fold = |text: &str| {
        let text = text.replace('\\', "/");
        if cfg!(windows) {
            text.to_ascii_lowercase()
        } else {
            text
        }
    };
    let (folded, home) = (fold(text), fold(home));
    let mut out = String::new();
    let mut copied = 0;
    for (at, _) in folded.match_indices(&home) {
        let end = at + home.len();
        let name_goes_on = folded[end..]
            .chars()
            .next()
            .is_some_and(|next| next.is_alphanumeric() || matches!(next, '_' | '-' | '.'));
        if at < copied || name_goes_on {
            continue;
        }
        out.push_str(&text[copied..at]);
        out.push('~');
        copied = end;
    }
    if copied == 0 {
        return Cow::Borrowed(text);
    }
    out.push_str(&text[copied..]);
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logs_leave_the_home_out() {
        let home = "/home/kim";
        assert_eq!(
            home_replaced("found /home/kim/.local/share/Steam", home),
            "found ~/.local/share/Steam"
        );
        assert_eq!(home_replaced("in /home/kim", home), "in ~");
        assert_eq!(home_replaced("/home/kimberly/x", home), "/home/kimberly/x");
        assert_eq!(
            home_replaced(
                r"at C:\Users\Kim\AppData and C:/Users/Kim/x",
                r"C:\Users\Kim"
            ),
            r"at ~\AppData and ~/x"
        );
        if cfg!(windows) {
            assert_eq!(home_replaced(r"c:\users\kim\x", r"C:\Users\Kim"), r"~\x");
        }
    }
}
