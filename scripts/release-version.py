# SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
# SPDX-License-Identifier: GPL-3.0-or-later

"""Sets the version of a release everywhere it is written, or checks a tag
against them.

    python scripts/release-version.py 0.8.0
    python scripts/release-version.py --check 0.8.0

The first form refuses a version whose tag exists already, here or on
origin, as a ruleset keeps `v*` tags from moving, and one without the
store notes of its Android version code. It writes the app, the server,
their lock files, the AppStream releases, the sample data, the server
version of deploy/server/.env.example, the example of the bug report and
the dated heading of CHANGELOG.md, only once every one of them matched,
and leaves the commit to you. The second form fails when any of them names another
version or the store notes are missing, which the release workflow runs
first, before the long builds.
"""

import datetime
import json
import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
DESKTOP = ROOT / "apps/desktop"
API = ROOT / "apps/api"
SEMVER = re.compile(r"^\d+\.\d+\.\d+$")
# What F-Droid and other stores show of each version, by its version code.
STORE_NOTES = ROOT / "fastlane/metadata/android/en-US/changelogs"
# The first version with an Android app. Each release from it on has notes.
FIRST_ANDROID_VERSION = (0, 8, 0)
# The sample data runs as the version being released, which has shown its
# news, and offers the news of the one before with ?whatsnew.
MOCK = DESKTOP / "src/dev/mock-ipc.ts"
MOCK_VERSION = re.compile(r'(case "get_app_version":\s*return )"([^"]+)";')
MOCK_NEWS = re.compile(r'(params\.has\("whatsnew"\) \? )"([^"]+)" : "([^"]+)"')
# The server version operators may stay on, as the example of its setting.
SERVER_ENV = ROOT / "deploy/server/.env.example"
SERVER_VERSION = re.compile(r"^(#VAULTIME_VERSION=)(\S+)$", re.M)
# The version the bug report shows as its example.
BUG_REPORT = ROOT / ".github/ISSUE_TEMPLATE/bug_report.yml"
BUG_REPORT_VERSION = re.compile(r'(\bid: version\r?\n(?:[ \t]+.*\r?\n)*?[ \t]+placeholder: )"([^"]+)"')


def read(path):
    return path.read_bytes().decode()


def write(path, text):
    path.write_bytes(text.encode())


def swap(texts, path, pattern, replacement, count=1):
    """Swaps in `texts`, the new text of each file by its path, which bump
    writes only once every swap matched, so a miss leaves no file changed."""
    text = texts[path] if path in texts else read(path)
    new, found = re.subn(pattern, replacement, text, count=count, flags=re.M)
    if found != count:
        sys.exit(f"{path.relative_to(ROOT)}: expected {count} match of {pattern}, nothing was written")
    texts[path] = new


def current():
    return json.loads(read(DESKTOP / "src-tauri/tauri.conf.json"))["version"]


def lock_version(path, name):
    match = re.search(rf'^name = "{name}"\r?\nversion = "([^"]+)"', read(path), re.M)
    return match.group(1) if match else None


def written():
    """Every place a release names its version, with what it says."""
    package = json.loads(read(DESKTOP / "package.json"))
    lock = json.loads(read(DESKTOP / "package-lock.json"))
    cargo = re.search(r'^version = "([^"]+)"', read(DESKTOP / "src-tauri/Cargo.toml"), re.M)
    api = re.search(r'^version = "([^"]+)"', read(API / "Cargo.toml"), re.M)
    metainfo = re.search(r'<release version="([^"]+)"', read(ROOT / "packaging/linux/com.vaultime.app.metainfo.xml"))
    changelog = re.search(r"^## \[(\d+\.\d+\.\d+)\] - \d{4}-\d{2}-\d{2}\r?$", read(ROOT / "CHANGELOG.md"), re.M)
    mock = read(MOCK)
    mock_version = MOCK_VERSION.search(mock)
    mock_news = MOCK_NEWS.search(mock)
    server = SERVER_VERSION.search(read(SERVER_ENV))
    bug_report = BUG_REPORT_VERSION.search(read(BUG_REPORT))
    return {
        "tauri.conf.json": current(),
        "package.json": package["version"],
        "package-lock.json": lock["version"],
        "package-lock.json packages": lock["packages"][""]["version"],
        "desktop Cargo.toml": cargo.group(1) if cargo else None,
        "desktop Cargo.lock": lock_version(DESKTOP / "src-tauri/Cargo.lock", "vaultime"),
        "api Cargo.toml": api.group(1) if api else None,
        "api Cargo.lock": lock_version(API / "Cargo.lock", "vaultime-api"),
        "newest AppStream release": metainfo.group(1) if metainfo else None,
        "newest dated CHANGELOG.md entry": changelog.group(1) if changelog else None,
        "sample data": mock_version.group(2) if mock_version else None,
        "news the sample data has shown": mock_news.group(3) if mock_news else None,
        "deploy/server/.env.example": server.group(2) if server else None,
        "bug report": bug_report.group(2) if bug_report else None,
    }


def missing_store_notes(version):
    """The file of the store notes `version` needs, when it is missing. Tauri
    numbers an Android version as major * 1000000 + minor * 1000 + patch."""
    major, minor, patch = as_tuple(version)
    if (major, minor, patch) < FIRST_ANDROID_VERSION:
        return None
    notes = STORE_NOTES / f"{major * 1_000_000 + minor * 1_000 + patch}.txt"
    return None if notes.is_file() else notes


def check(version):
    wrong = {place: said for place, said in written().items() if said != version}
    for place, said in wrong.items():
        print(f"::error::{place} says {said}, the tag says {version}")
    notes = missing_store_notes(version)
    if notes:
        print(f"::error::{notes.relative_to(ROOT).as_posix()} is missing, the store notes of {version}")
    if wrong or notes:
        sys.exit(1)
    print(f"every place says {version}")


def tag_exists(version):
    tag = f"v{version}"
    local = subprocess.run(["git", "-C", str(ROOT), "tag", "--list", tag], capture_output=True, text=True)
    remote = subprocess.run(
        ["git", "-C", str(ROOT), "ls-remote", "--tags", "origin", f"refs/tags/{tag}"],
        capture_output=True,
        text=True,
    )
    if remote.returncode != 0:
        sys.exit("could not ask origin for its tags")
    return bool(local.stdout.strip() or remote.stdout.strip())


def as_tuple(version):
    return tuple(int(part) for part in version.split("."))


def bump(version):
    old = current()
    if as_tuple(version) <= as_tuple(old):
        sys.exit(f"{version} is not past {old}")
    if tag_exists(version):
        sys.exit(f"the tag v{version} exists already, pick the next version")
    notes = missing_store_notes(version)
    if notes:
        sys.exit(f"write the store notes of {version} into {notes.relative_to(ROOT).as_posix()} first")
    changelog = ROOT / "CHANGELOG.md"
    if "\n## [Unreleased]" not in read(changelog).replace("\r\n", "\n"):
        sys.exit("CHANGELOG.md has no Unreleased entry to date")
    today = datetime.date.today().isoformat()

    texts = {}
    swap(texts, DESKTOP / "src-tauri/tauri.conf.json", r'^  "version": "[^"]+"', f'  "version": "{version}"')
    swap(texts, DESKTOP / "package.json", r'^  "version": "[^"]+"', f'  "version": "{version}"')
    # The lock names the app at its top and as its own package.
    swap(texts, DESKTOP / "package-lock.json", r'^  "version": "[^"]+"', f'  "version": "{version}"')
    swap(texts, DESKTOP / "package-lock.json", r'^      "version": "[^"]+"', f'      "version": "{version}"')
    swap(texts, DESKTOP / "src-tauri/Cargo.toml", r'^version = "[^"]+"', f'version = "{version}"')
    swap(texts, DESKTOP / "src-tauri/Cargo.lock", r'^(name = "vaultime"\r?\nversion = )"[^"]+"', rf'\g<1>"{version}"')
    swap(texts, API / "Cargo.toml", r'^version = "[^"]+"', f'version = "{version}"')
    swap(texts, API / "Cargo.lock", r'^(name = "vaultime-api"\r?\nversion = )"[^"]+"', rf'\g<1>"{version}"')
    swap(
        texts,
        ROOT / "packaging/linux/com.vaultime.app.metainfo.xml",
        r"^(\s*)<releases>(\r?\n)",
        rf'\g<1><releases>\g<2>\g<1>  <release version="{version}" date="{today}"/>\g<2>',
    )
    swap(texts, changelog, r"^## \[Unreleased\](?=\r?$)", f"## [{version}] - {today}")
    swap(texts, MOCK, MOCK_VERSION.pattern, rf'\g<1>"{version}";')
    swap(texts, MOCK, MOCK_NEWS.pattern, rf'\g<1>"{old}" : "{version}"')
    swap(texts, SERVER_ENV, SERVER_VERSION.pattern, rf"\g<1>{version}")
    swap(texts, BUG_REPORT, BUG_REPORT_VERSION.pattern, rf'\g<1>"{version}"')
    for path, text in texts.items():
        write(path, text)
    check(version)
    print(f'Now commit "repo: release {version}" last, land it on main through a pull request and wait for CI on main before the tag.')


def main(args):
    if len(args) == 2 and args[0] == "--check":
        version = args[1].removeprefix("v")
    elif len(args) == 1:
        version = args[0].removeprefix("v")
    else:
        sys.exit(__doc__)
    if not SEMVER.match(version):
        sys.exit(f"{version} is no version like 0.8.0")
    if args[0] == "--check":
        check(version)
    else:
        bump(version)


if __name__ == "__main__":
    main(sys.argv[1:])
