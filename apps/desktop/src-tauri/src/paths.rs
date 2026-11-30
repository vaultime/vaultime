// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Paths as text, compared the way the file system of this platform does.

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
