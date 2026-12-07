// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Stands in for the C compiler and archiver of a Mac in `mac-clippy.sh`,
//! so the build scripts of a check for macOS run without one. A check
//! links nothing, so it only creates the files it is asked for, empty.

fn touch(path: &str) {
    if let Err(error) = std::fs::write(path, b"") {
        eprintln!("stand-in-cc: could not write {path}: {error}");
        std::process::exit(1);
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        if arg == "-o" {
            if let Some(out) = rest.next() {
                touch(out);
            }
        } else if let Some(out) = arg.strip_prefix("-o").filter(|out| !out.is_empty()) {
            touch(out);
        } else if arg.ends_with(".a") {
            // ar names the archive it writes first.
            touch(arg);
        }
    }
}
