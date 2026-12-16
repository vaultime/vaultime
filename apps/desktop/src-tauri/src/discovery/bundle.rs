// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! macOS app bundles. A Mac game is a `.app` folder, and what runs, and so
//! what the tracker sees, is the program inside it that its `Info.plist`
//! names. Launchers may name the bundle or that program, and a player who
//! adds a game by hand picks the bundle, which the library keeps as picked.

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
    let programs = bundle.join("Contents").join("MacOS");
    let named = info_string(bundle, "CFBundleExecutable");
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

/// The category of games in an `Info.plist`, as the App Store and macOS
/// sort apps.
const GAMES_CATEGORY: &str = "public.app-category.games";

/// What each category starts with, and what one kind of games ends with,
/// as in `public.app-category.puzzle-games`.
const CATEGORY_PREFIX: &str = "public.app-category.";
const GAMES_KIND_SUFFIX: &str = "-games";

/// Whether `bundle` says it is a game, by the category its `Info.plist`
/// gives: games, or one kind of them.
pub(crate) fn is_game(bundle: &Path) -> bool {
    info_string(bundle, "LSApplicationCategoryType")
        .is_some_and(|category| is_game_category(&category))
}

fn is_game_category(category: &str) -> bool {
    let category = category.to_ascii_lowercase();
    category == GAMES_CATEGORY
        || category.strip_prefix(CATEGORY_PREFIX).is_some_and(|kind| {
            kind.len() > GAMES_KIND_SUFFIX.len() && kind.ends_with(GAMES_KIND_SUFFIX)
        })
}

/// The bundle `program` runs from: the closest one around it, so a helper
/// app inside a game is the helper.
pub(crate) fn of_program(program: &Path) -> Option<&Path> {
    program.ancestors().skip(1).find(|path| is_bundle(path))
}

/// `program` itself, or the program inside it when it is an app bundle.
pub(crate) fn resolve(program: PathBuf) -> PathBuf {
    if is_bundle(&program) {
        self::program(&program).unwrap_or(program)
    } else {
        program
    }
}

/// The program that runs for a game whose program the library names as
/// `path`: `resolve` of it, as the tracker and discovery match the program
/// inside a bundle the player picked.
pub(crate) fn runs_for(path: &str) -> String {
    resolve(PathBuf::from(path)).to_string_lossy().into_owned()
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

/// The text of `key` in the `Info.plist` of `bundle`, which Xcode often
/// writes binary.
#[cfg(target_os = "macos")]
fn info_string(bundle: &Path, key: &str) -> Option<String> {
    let info = plist::Value::from_file(bundle.join("Contents").join("Info.plist")).ok()?;
    let value = info.as_dictionary()?.get(key)?.as_string()?.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

/// The text of `key` in the `Info.plist` of `bundle` read as XML, as only a
/// Mac runs bundles. A binary one gives `None`.
#[cfg(not(target_os = "macos"))]
fn info_string(bundle: &Path, key: &str) -> Option<String> {
    let plist = fs::read_to_string(bundle.join("Contents").join("Info.plist")).ok()?;
    plist_string(&plist, key)
}

/// The text of `key` in an XML property list.
#[cfg(any(not(target_os = "macos"), test))]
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
    write_bundle_in(bundle, program, None)
}

/// `write_bundle` with the category its `Info.plist` gives, if any.
#[cfg(test)]
pub(crate) fn write_bundle_in(bundle: &Path, program: &str, category: Option<&str>) -> PathBuf {
    let programs = bundle.join("Contents").join("MacOS");
    fs::create_dir_all(&programs).unwrap();
    let category = category.map_or_else(String::new, |category| {
        format!("\t<key>LSApplicationCategoryType</key>\n\t<string>{category}</string>\n")
    });
    fs::write(
        bundle.join("Contents").join("Info.plist"),
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\">\n<dict>\n\
             \t<key>CFBundleName</key>\n\t<string>Game</string>\n{category}\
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
    fn finds_program_plist_names() {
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
    fn program_falls_back_without_plist() {
        // The program named like the bundle, else the only one there.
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
    fn bundle_is_game_by_category() {
        let root = crate::test_support::scratch("bundle-category");
        let game = root.join("Velvet Static.app");
        let program = write_bundle_in(
            &game,
            "VelvetStatic",
            Some("public.app-category.puzzle-games"),
        );
        let pages = root.join("Pages.app");
        write_bundle_in(&pages, "Pages", Some("public.app-category.productivity"));
        let plain = root.join("Plain.app");
        write_bundle(&plain, "Plain");

        assert!(is_game(&game));
        assert!(!is_game(&pages));
        assert!(!is_game(&plain), "no category");
        assert!(!is_game(&root.join("Gone.app")));
        assert_eq!(of_program(&program), Some(game.as_path()));
        let helper = write_bundle(&game.join("Contents/Frameworks/Helper.app"), "Helper");
        assert_eq!(
            of_program(&helper),
            Some(game.join("Contents/Frameworks/Helper.app").as_path())
        );
        assert_eq!(of_program(&root.join("loose")), None);
    }

    #[test]
    fn game_categories_count() {
        // Every kind of games category counts too, in any letter case.
        for category in [
            "public.app-category.games",
            "public.app-category.role-playing-games",
            "Public.App-Category.Word-Games",
        ] {
            assert!(is_game_category(category), "{category}");
        }
        for category in [
            "public.app-category.music",
            "public.app-category.games-extra",
            "public.app-category.-games",
            "games",
            "",
        ] {
            assert!(!is_game_category(category), "{category}");
        }
    }

    /// Xcode writes `Info.plist` binary, which only the Mac's reader takes.
    #[cfg(target_os = "macos")]
    #[test]
    fn reads_a_binary_info_plist() {
        let root = crate::test_support::scratch("bundle-binary");
        let bundle = root.join("Velvet Static.app");
        let programs = bundle.join("Contents/MacOS");
        fs::create_dir_all(&programs).unwrap();
        fs::write(programs.join("Main"), b"").unwrap();
        fs::write(programs.join("Helper"), b"").unwrap();
        let mut info = plist::Dictionary::new();
        info.insert("CFBundleExecutable".into(), "Main".into());
        info.insert(
            "LSApplicationCategoryType".into(),
            "public.app-category.games".into(),
        );
        plist::Value::Dictionary(info)
            .to_file_binary(bundle.join("Contents/Info.plist"))
            .unwrap();

        assert_eq!(program(&bundle), Some(programs.join("Main")));
        assert!(is_game(&bundle));
    }

    #[test]
    fn reads_xml_plist_strings() {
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
