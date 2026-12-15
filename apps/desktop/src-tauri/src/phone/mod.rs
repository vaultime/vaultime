// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The phone app on top of the core. It never sees a game run but reads
//! what was played from the usage history, and its page says what the
//! desktop shows in message boxes. The core it opens is the process's one,
//! which tests check on every platform.

#[cfg(target_os = "android")]
pub(crate) mod android;
#[cfg(mobile)]
pub(crate) mod app;
#[cfg(mobile)]
pub(crate) mod bars;
#[cfg(mobile)]
pub(crate) mod documents;
#[cfg(mobile)]
pub(crate) mod network;
#[cfg(mobile)]
pub(crate) mod notices;
#[cfg(any(target_os = "android", test))]
pub(crate) mod pass;
pub(crate) mod shared;
pub(crate) mod side;
#[cfg(mobile)]
pub(crate) mod usage;
#[cfg(target_os = "android")]
pub(crate) mod worker;

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    #[test]
    fn only_window_reads_ndk_context() {
        // A process the worker started never has it, see `android`.
        let needle = concat!("ndk_", "context::");
        let mut readers = Vec::new();
        let mut folders = vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else if fs::read_to_string(&path).is_ok_and(|code| code.contains(needle)) {
                    readers.push(path.file_name().unwrap().to_string_lossy().into_owned());
                }
            }
        }
        assert_eq!(readers, ["app.rs"]);
    }
}
