# SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
# SPDX-License-Identifier: AGPL-3.0-or-later

"""Writes the notices of the Rust crates the server links in, each license
text once, for the server image. The image's build stage runs it after the
build, which downloaded every crate it reads.

    python3 third_party_notices.py <output>
"""

import hashlib
import json
import pathlib
import re
import subprocess
import sys

LICENSE_FILE = re.compile(r"^(licen[cs]e|copying|notice)", re.IGNORECASE)
# Width of the rule above each license text.
RULE_CHARS = 72


def license_texts(folder):
    """The license files of a crate folder, each as trimmed text."""
    files = sorted(entry for entry in folder.iterdir() if entry.is_file() and LICENSE_FILE.match(entry.name))
    texts = (entry.read_text(encoding="utf-8", errors="replace").replace("\r\n", "\n").strip() for entry in files)
    return [text for text in texts if text]


def host():
    info = subprocess.run(["rustc", "-vV"], capture_output=True, text=True, check=True).stdout
    return next(line.split(": ", 1)[1] for line in info.splitlines() if line.startswith("host: "))


def crates():
    """The crates the server links in on this platform, without build and dev dependencies."""
    metadata = json.loads(
        subprocess.run(
            ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", host()],
            capture_output=True,
            text=True,
            check=True,
        ).stdout
    )
    packages = {pkg["id"]: pkg for pkg in metadata["packages"]}
    nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
    root = metadata["resolve"]["root"]
    seen = set()
    stack = [root]
    while stack:
        found = stack.pop()
        if found in seen:
            continue
        seen.add(found)
        for dep in nodes[found]["deps"]:
            if any(kind["kind"] is None for kind in dep["dep_kinds"]):
                stack.append(dep["pkg"])
    seen.discard(root)
    listed = []
    for found in seen:
        pkg = packages[found]
        listed.append(
            {
                "name": pkg["name"],
                "version": pkg["version"],
                "license": pkg.get("license") or "see its license file",
                "home": pkg.get("repository") or pkg.get("homepage") or f"https://crates.io/crates/{pkg['name']}",
                "texts": license_texts(pathlib.Path(pkg["manifest_path"]).parent),
            }
        )
    return sorted(listed, key=lambda pkg: (pkg["name"], pkg["version"]))


def main(output):
    listed = crates()
    texts = {}
    for pkg in listed:
        for text in pkg["texts"]:
            key = hashlib.sha256(text.encode()).hexdigest()
            texts.setdefault(key, {"text": text, "users": []})["users"].append(f"{pkg['name']} {pkg['version']}")
    lines = [
        "Third-party notices for the Vaultime server",
        "",
        "The Vaultime server is free software under the GNU Affero General Public",
        "License, version 3 or later. It links in the Rust crates below, each",
        "under its own license. Each crate names its license and where it comes",
        "from, and the license texts the crates carry follow after the list. A",
        "crate without a text of its own is under the license it names.",
        "",
        f"Rust crates ({len(listed)})",
        "",
    ]
    lines += [f"{pkg['name']} {pkg['version']}, {pkg['license']}, {pkg['home']}" for pkg in listed]
    lines += ["", f"License texts ({len(texts)})", ""]
    for known in texts.values():
        lines += ["-" * RULE_CHARS, f"For {', '.join(known['users'])}:", "", known["text"], ""]
    pathlib.Path(output).write_text("\n".join(lines).rstrip() + "\n", encoding="utf-8", newline="\n")
    print(f"third-party notices: {len(listed)} rust crates, {len(texts)} license texts")


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    main(sys.argv[1])
