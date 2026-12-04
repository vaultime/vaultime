// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! macOS app bundles. A Mac game is a `.app` folder, and what runs, and so
//! what the tracker sees, is the program inside it that its `Info.plist`
//! names. Launchers may name the bundle or that program.

use std::fs;
use std::path::{Path, PathBuf};

/// Whether `path` is an app bundle.
pub(crate) fn is_bundle(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
        && path.join("Contents").is_dir()
}

/// The program inside `bundle`: the one its `Info.plist` names, else the
/// one named like the bundle, else the only one there.
pub(crate) fn program(bundle: &Path) -> Option<PathBuf> {
    let contents = bundle.join("Contents");
    let programs = contents.join("MacOS");
    let named = fs::read_to_string(contents.join("Info.plist"))
        .ok()
        .and_then(|plist| plist_string(&plist, "CFBundleExecutable"));
    let stem = bundle
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned());
    named
        .into_iter()
        .chain(stem)
        .map(|name| programs.join(name))
        .find(|path| path.is_file())
        .or_else(|| only(&programs, Path::is_file))
}

/// `program` itself, or the program inside it when it is an app bundle.
pub(crate) fn resolve(program: PathBuf) -> PathBuf {
    if is_bundle(&program) {
        self::program(&program).unwrap_or(program)
    } else {
        program
    }
}

/// `folder` when it is an app bundle, else the only bundle right inside it.
pub(crate) fn in_folder(folder: &Path) -> Option<PathBuf> {
    if is_bundle(folder) {
        return Some(folder.to_path_buf());
    }
    only(folder, is_bundle)
}

/// The only entry of `folder` that `fits`.
fn only(folder: &Path, fits: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let mut found = fs::read_dir(folder)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| fits(path));
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

/// The text of `key` in an XML property list. A binary one is not text, so
/// it gives `None` and the bundle's name stands in.
fn plist_string(plist: &str, key: &str) -> Option<String> {
    let (_, after) = plist.split_once(&format!("<key>{key}</key>"))?;
    let (value, _) = after
        .trim_start()
        .strip_prefix("<string>")?
        .split_once("</string>")?;
    let value = value
        .trim()
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&");
    (!value.is_empty()).then_some(value)
}

/// Writes an app bundle at `bundle` whose `Info.plist` names `program`, and
/// that program. Returns the program's path.
#[cfg(test)]
pub(crate) fn write_bundle(bundle: &Path, program: &str) -> PathBuf {
    let programs = bundle.join("Contents").join("MacOS");
    fs::create_dir_all(&programs).unwrap();
    fs::write(
        bundle.join("Contents").join("Info.plist"),
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\">\n<dict>\n\
             \t<key>CFBundleName</key>\n\t<string>Game</string>\n\
             \t<key>CFBundleExecutable</key>\n\t<string>{program}</string>\n</dict>\n</plist>\n"
        ),
    )
    .unwrap();
    let path = programs.join(program);
    fs::write(&path, b"").unwrap();
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_program_its_plist_names() {
        let root = crate::test_support::scratch("bundle-test");
        let bundle = root.join("Velvet Static.app");
        let program = write_bundle(&bundle, "VelvetStatic");
        fs::write(bundle.join("Contents/MacOS/crashpad_handler"), b"").unwrap();

        assert!(is_bundle(&bundle));
        assert_eq!(super::program(&bundle), Some(program.clone()));
        assert_eq!(resolve(bundle.clone()), program);
        assert_eq!(resolve(program.clone()), program, "a program stays");
        assert_eq!(in_folder(&root), Some(bundle.clone()));
        assert_eq!(in_folder(&bundle), Some(bundle));
    }

    #[test]
    fn falls_back_to_the_name_or_the_only_program() {
        let root = crate::test_support::scratch("bundle-plain");
        let named = root.join("Game.app/Contents/MacOS");
        fs::create_dir_all(&named).unwrap();
        fs::write(named.join("Game"), b"").unwrap();
        fs::write(named.join("Helper"), b"").unwrap();
        fs::write(
            root.join("Game.app/Contents/Info.plist"),
            b"bplist00\xd1\x01",
        )
        .unwrap();
        assert_eq!(program(&root.join("Game.app")), Some(named.join("Game")));

        let single = root.join("Other.app/Contents/MacOS");
        fs::create_dir_all(&single).unwrap();
        fs::write(single.join("run"), b"").unwrap();
        assert_eq!(program(&root.join("Other.app")), Some(single.join("run")));
        assert_eq!(in_folder(&root), None, "two bundles");

        let folder = root.join("Not a bundle.app");
        fs::create_dir_all(&folder).unwrap();
        assert!(!is_bundle(&folder));
        assert_eq!(resolve(folder.clone()), folder);
    }

    #[test]
    fn reads_strings_from_xml_property_lists() {
        let plist = "<key>CFBundleExecutable</key>\n  <string>Tom &amp; Jerry</string>";
        assert_eq!(
            plist_string(plist, "CFBundleExecutable").as_deref(),
            Some("Tom & Jerry")
        );
        assert_eq!(plist_string(plist, "CFBundleName"), None);
        assert_eq!(
            plist_string("<key>CFBundleExecutable</key><true/>", "CFBundleExecutable"),
            None
        );
    }
}
