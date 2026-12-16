#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
# SPDX-License-Identifier: GPL-3.0-or-later
"""Builds the website into dist-site: the landing page, its styles and art,
the fonts the app ships, the documentation, the screenshots and HTML versions
of the privacy policy and the changelog, and the demo of the landing page.

    python scripts/build-site.py

Needs `npm ci` in apps/desktop first for the font files and the demo. The
fonts are served with the site, so visitors make no requests to font services.
The demo in /demo is the app's frontend with its sample data, built with
VITE_DEMO, which leaves out what needs files, other PCs or the internet.

The pictures that explain the app are built here for the landing page and
the docs alike: the bar of the three kinds of time of a sample session
(<!--times-->), the trust labels as the badges the app shows, the launcher
marks of launcher-marks.json as the app's rail draws them (<!--launchers-->
and over each guide to a launcher) and the line icons of
docs/site/icons.json, which scripts/site-icons.mjs writes (<!--icon:name-->
and beside each page of the docs). The build fails on a link to a section a
page does not have, a page of the docs without an icon and a guide to a
launcher without its mark.

The documentation lives in docs/site/docs, one Markdown file per page. Its
sidebar, page order and groups come from DOCS_NAV below, so a new page is a
new file plus one line there. The guides in docs/site/guides work the same
way with GUIDES_NAV.

Every page gets its own search title, description, canonical address and
Open Graph tags with assets/social-preview.png, which
scripts/social-preview.sh draws. The landing page also describes the app
for search engines, and sitemap.xml and robots.txt list what they may show.
"""

import datetime
import functools
import hashlib
import html
import json
import os
import re
import shutil
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SITE = ROOT / "docs/site"
DOCS = SITE / "docs"
GUIDES = SITE / "guides"
SCREENSHOTS = ROOT / "assets/screenshots"
ART = SITE / "art"
OUT = ROOT / "dist-site"
DESKTOP = ROOT / "apps/desktop"
FONTS = DESKTOP / "node_modules/@fontsource-variable"
DEMO_COVERS = ROOT / "assets/mock-covers"
DEMO_SHOTS = ROOT / "assets/mock-screenshots"
REPO_URL = "https://github.com/vaultime/vaultime"
SITE_URL = "https://vaultime.org"
SOCIAL_PREVIEW = ROOT / "assets/social-preview.png"
TAURI_CONFIG = ROOT / "apps/desktop/src-tauri/tauri.conf.json"

FONT_FILES = {
    "mona-sans-normal.woff2": FONTS / "mona-sans/files/mona-sans-latin-standard-normal.woff2",
    "mona-sans-italic.woff2": FONTS / "mona-sans/files/mona-sans-latin-standard-italic.woff2",
    "newsreader-normal.woff2": FONTS / "newsreader/files/newsreader-latin-standard-normal.woff2",
    "newsreader-italic.woff2": FONTS / "newsreader/files/newsreader-latin-standard-italic.woff2",
    "geist.woff2": FONTS / "geist/files/geist-latin-wght-normal.woff2",
    "geist-mono.woff2": FONTS / "geist-mono/files/geist-mono-latin-wght-normal.woff2",
    # The Open Font License asks for its text next to every copy of the fonts.
    "mona-sans-LICENSE.txt": FONTS / "mona-sans/LICENSE",
    "newsreader-LICENSE.txt": FONTS / "newsreader/LICENSE",
    "geist-LICENSE.txt": FONTS / "geist/LICENSE",
    "geist-mono-LICENSE.txt": FONTS / "geist-mono/LICENSE",
}

# Output page, title, Markdown source and search description of every text
# page. A page without a description stays out of search results.
PAGES = [
    ("privacy.html", "Privacy policy", ROOT / "docs/legal/privacy-policy.md",
     "What Vaultime keeps on your PC and your phone, what a cloud backup server stores and how to reach the person responsible for the website."),
    ("changelog.html", "Changelog", ROOT / "CHANGELOG.md",
     "Every Vaultime release and what changed in it, newest first."),
    ("download-soon.html", "Download not available", SITE / "pages/download-soon.md", None),
    ("404.html", "Page not found", SITE / "pages/404.md", None),
]
UNLISTED = {name for name, _, _, description in PAGES if description is None}

# The documentation in sidebar order: groups of source file and sidebar label.
DOCS_NAV = [
    ("Start", [
        ("index.md", "Overview"),
        ("getting-started.md", "Getting started"),
        ("devices.md", "Adding and replacing devices"),
        ("library.md", "Home and the library"),
    ]),
    ("Playtime", [
        ("counting.md", "How playtime is counted"),
        ("journal-and-stats.md", "The journal and stats"),
        ("game-pages.md", "Game pages and artwork"),
    ]),
    ("Trust", [
        ("trust-labels.md", "Trust labels"),
        ("ledger.md", "The ledger and integrity"),
        ("several-pcs.md", "Several PCs"),
    ]),
    ("Your data", [
        ("backups.md", "Backups"),
        ("own-server.md", "Your own server"),
        ("data-and-privacy.md", "Your data and privacy"),
    ]),
    ("Help", [
        ("platforms.md", "Platforms and Linux"),
        ("steam-deck.md", "Steam Deck Game Mode"),
        ("game-mode-plugins.md", "Game Mode for plugin authors"),
        ("troubleshooting.md", "Troubleshooting"),
    ]),
]

# The guides to playtime in each launcher, as DOCS_NAV.
GUIDES_NAV = [
    ("Overview", [
        ("index.md", "All guides"),
        ("all-your-playtime.md", "All your playtime in one place"),
    ]),
    ("Launchers", [
        ("steam-playtime.md", "Steam"),
        ("steam-deck-playtime.md", "Steam Deck"),
        ("epic-games-playtime.md", "Epic Games"),
        ("gog-galaxy-playtime.md", "GOG Galaxy"),
        ("xbox-app-playtime.md", "Xbox app"),
        ("ea-app-playtime.md", "EA app"),
        ("ubisoft-connect-playtime.md", "Ubisoft Connect"),
        ("battle-net-playtime.md", "Battle.net"),
        ("riot-games-playtime.md", "League of Legends and VALORANT"),
        ("hoyoplay-playtime.md", "HoYoPlay"),
        ("linux-playtime.md", "Heroic and Lutris on Linux"),
    ]),
]

# The marks and the line symbols the app draws for launchers, which the
# landing page draws too.
LAUNCHER_MARKS = DESKTOP / "src/components/brand/launcher-marks.json"
LAUNCHER_SYMBOLS = DESKTOP / "src/components/brand/launcher-symbols.json"

# The license of the icon set the symbols come from, which ships beside
# them on the site.
ICONS_LICENSE = DESKTOP / "node_modules/lucide-react/LICENSE"

# The launchers the landing page shows by their marks or symbols, in this
# order, with the guide of each where one exists. The build fails when the
# app has a mark or a symbol this list leaves out.
MARKED_LAUNCHERS = [
    ("steam", "Steam", "steam-playtime.md"),
    ("epic", "Epic Games", "epic-games-playtime.md"),
    ("gog", "GOG", "gog-galaxy-playtime.md"),
    ("ea", "EA app", "ea-app-playtime.md"),
    ("ubisoft", "Ubisoft Connect", "ubisoft-connect-playtime.md"),
    ("battlenet", "Battle.net", "battle-net-playtime.md"),
    ("riot", "Riot", "riot-games-playtime.md"),
    ("rockstar", "Rockstar", None),
    ("itch", "itch.io", None),
    ("legacy", "Legacy Games", None),
    ("heroic", "Heroic", "linux-playtime.md"),
    ("lutris", "Lutris", "linux-playtime.md"),
    ("xbox", "Xbox", "xbox-app-playtime.md"),
    ("hoyoplay", "HoYoPlay", "hoyoplay-playtime.md"),
    ("amazon", "Amazon Games", None),
]

# The launchers that have neither, named under the others.
UNMARKED_LAUNCHERS = [
    ("Wargaming Game Center", None),
    ("Big Fish", None),
]

# One session of the sample game, the evening of the landing page's
# journal, as its parts of active and idle time in minutes, with a note
# under each idle part.
TIME_FIGURE_START = (18, 40)
TIME_FIGURE_PARTS = [
    ("active", 75, None),
    ("idle", 14, "Away"),
    ("active", 146, None),
    ("idle", 10, "In the background"),
]

# The trust labels, which their page of the docs draws as the badges the
# app shows.
TRUST_LABELS = ["Local", "Suspicious", "Recovered", "Edited", "Manual"]
TRUST_LABELS_PAGE = "trust-labels.md"

# The line icons the website draws, which scripts/site-icons.mjs writes.
SITE_ICONS = SITE / "icons.json"

# The launcher each guide is about, by its mark or symbol.
GUIDE_MARKS = {
    "steam-playtime.md": "steam",
    "steam-deck-playtime.md": "steam",
    "epic-games-playtime.md": "epic",
    "gog-galaxy-playtime.md": "gog",
    "xbox-app-playtime.md": "xbox",
    "ea-app-playtime.md": "ea",
    "ubisoft-connect-playtime.md": "ubisoft",
    "battle-net-playtime.md": "battlenet",
    "riot-games-playtime.md": "riot",
    "hoyoplay-playtime.md": "hoyoplay",
    "linux-playtime.md": "heroic",
}

# The icon of each page of the docs, on the overview.
DOC_ICONS = {
    "getting-started.md": "rocket",
    "devices.md": "monitor-smartphone",
    "library.md": "library-big",
    "counting.md": "timer",
    "journal-and-stats.md": "book-open",
    "game-pages.md": "image",
    "trust-labels.md": "badge-check",
    "ledger.md": "file-lock",
    "several-pcs.md": "layers",
    "backups.md": "archive",
    "own-server.md": "server",
    "data-and-privacy.md": "shield",
    "platforms.md": "laptop",
    "steam-deck.md": "gamepad-directional",
    "game-mode-plugins.md": "terminal",
    "troubleshooting.md": "life-buoy",
}

# A page lists its sections beside the text once it has this many.
TOC_MIN_SECTIONS = 3

CALLOUTS = {"NOTE": "Note", "TIP": "Tip", "CAUTION": "Caution"}


def section_url(prefix, source):
    return prefix if source == "index.md" else f"{prefix}{source.removesuffix('.md')}/"


def doc_url(source):
    return section_url("/docs/", source)


def guide_url(source):
    return section_url("/guides/", source)


# Links between the Markdown files point at their pages instead, found by
# file name, so two pages may not share one. The guides link to their
# overview as /guides/, since the docs have an index.md too.
def page_urls():
    urls = {}
    pages = [(source.name, f"/{page}") for page, _, source, _ in PAGES]
    pages += [(source, doc_url(source)) for _, entries in DOCS_NAV for source, _ in entries]
    pages += [(source, guide_url(source)) for _, entries in GUIDES_NAV for source, _ in entries if source != "index.md"]
    for name, url in pages:
        if name in urls:
            raise SystemExit(f"Two pages are named {name}, so links to it would be ambiguous")
        urls[name] = url
    return urls


URL_FOR_SOURCE = page_urls()

# Links to a section of a page, as the page's address (None for the page
# the link is on), the section's id and the link as written, checked once
# every page is rendered, so a renamed heading fails the build.
SECTION_LINKS = []
# The ids of the headings of every rendered page, by its address.
PAGE_IDS = {}


def link_target(target):
    if re.match(r"[a-z]+:", target) or target.startswith("/"):
        return target
    if target.startswith("#"):
        SECTION_LINKS.append((None, target[1:], target))
        return target
    path, _, anchor = target.partition("#")
    name = Path(path).name
    folder = Path(path).parent.name
    if folder == "screenshots":
        return f"/screenshots/{name}"
    if folder == "art":
        return f"/art/{name}"
    if name.endswith(".md") and name not in URL_FOR_SOURCE:
        raise SystemExit(f"Link to a page the site does not have: {target}")
    url = URL_FOR_SOURCE.get(name, path)
    if anchor and name in URL_FOR_SOURCE:
        SECTION_LINKS.append((url, anchor, target))
    return url + (f"#{anchor}" if anchor else "")


def inline(text):
    codes = []

    def keep_code(match):
        codes.append(f"<code>{match.group(1)}</code>")
        return f"\x00{len(codes) - 1}\x00"

    text = html.escape(text, quote=False)
    text = re.sub(r"`(.+?)`", keep_code, text)
    text = re.sub(
        r"\+\+(.+?)\+\+",
        lambda match: "+".join(f"<kbd>{key}</kbd>" for key in match.group(1).split("+")),
        text,
    )
    text = re.sub(r"\*\*(.+?)\*\*", r"<strong>\1</strong>", text)
    text = re.sub(r"(?<![*\w])\*(?=\S)(.+?)(?<=\S)\*(?![*\w])", r"<em>\1</em>", text)

    def link(match):
        label, target = match.group(1), html.unescape(match.group(2))
        return f'<a href="{html.escape(link_target(target))}">{label}</a>'

    text = re.sub(r"\[([^\]]+)\]\(([^)]+)\)", link, text)
    # "[Unreleased]" in a heading is a reference without a target.
    text = re.sub(r"\[([^\]]+)\]", r"\1", text)
    return re.sub(r"\x00(\d+)\x00", lambda match: codes[int(match.group(1))], text)


def plain(fragment):
    """The text of an HTML fragment, without tags and entities."""
    return html.unescape(re.sub(r"<[^>]+>", "", fragment))


def slug(text):
    words = re.sub(r"[^\w\s-]", "", plain(text).lower())
    return re.sub(r"[\s-]+", "-", words).strip("-") or "section"


class Rendered:
    """HTML of a page with its title, lead sentence and sections."""

    def __init__(self):
        self.blocks = []
        self.title = ""
        self.lead = ""
        self.sections = []
        self.ids = set()

    def unique_id(self, text):
        base = slug(text)
        candidate, count = base, 2
        while candidate in self.ids:
            candidate, count = f"{base}-{count}", count + 1
        self.ids.add(candidate)
        return candidate


def markdown(text, anchors=False, rendered=None):
    """The Markdown the pages use: headings with ids, paragraphs, lists,
    tables, code blocks, callouts, definition lists, figures and inline marks.
    `::: name` on a line of its own leaves a marker the caller fills in."""
    out = rendered or Rendered()
    lines = text.splitlines()
    paragraph = []
    items = []
    list_tag = "ul"
    terms = []
    after_title = False

    def flush():
        nonlocal after_title
        if paragraph:
            body = inline(" ".join(paragraph))
            if after_title and not out.lead:
                out.lead = plain(body)
                out.blocks.append(f'<p class="lead">{body}</p>')
            else:
                out.blocks.append(f"<p>{body}</p>")
            paragraph.clear()
            after_title = False
        if items:
            out.blocks.append(f"<{list_tag}>" + "".join(f"<li>{inline(item)}</li>" for item in items) + f"</{list_tag}>")
            items.clear()
        if terms:
            rows = "".join(
                f"<div><dt>{inline(term)}</dt>" + "".join(f"<dd>{inline(part)}</dd>" for part in parts) + "</div>"
                for term, parts in terms
            )
            out.blocks.append(f"<dl>{rows}</dl>")
            terms.clear()

    index = 0
    while index < len(lines):
        line = lines[index]
        stripped = line.strip()
        heading = re.match(r"(#{1,4}) (.+)", stripped)
        ordered = re.match(r"\d+\. (.+)", stripped)
        figure = re.fullmatch(r'!\[([^\]]*)\]\(([^)\s]+)(?: "([^"]*)")?\)', stripped)
        upcoming_term = index + 1 < len(lines) and lines[index + 1].strip().startswith(": ")
        if not stripped:
            # Terms separated by blank lines stay in one list.
            next_term = index + 2 < len(lines) and lines[index + 1].strip() and lines[index + 2].strip().startswith(": ")
            if not (terms and next_term):
                flush()
        elif stripped.startswith("```"):
            flush()
            code = []
            index += 1
            while index < len(lines) and not lines[index].strip().startswith("```"):
                code.append(lines[index])
                index += 1
            out.blocks.append(f"<pre><code>{html.escape(chr(10).join(code), quote=False)}</code></pre>")
        elif heading:
            flush()
            level = len(heading.group(1))
            body = inline(heading.group(2))
            if level == 1:
                out.title = plain(body)
                out.blocks.append(f"<h1>{body}</h1>")
                after_title = True
            else:
                anchor_id = out.unique_id(body)
                link = f' <a class="anchor" href="#{anchor_id}" aria-label="Link to this section">#</a>' if anchors else ""
                out.blocks.append(f'<h{level} id="{anchor_id}">{body}{link}</h{level}>')
                if level in (2, 3):
                    out.sections.append((level, anchor_id, plain(body)))
        elif stripped.startswith("::: "):
            flush()
            out.blocks.append(f"<!--{stripped[4:].strip()}-->")
        elif figure:
            flush()
            alt, target, caption = figure.groups()
            caption_html = f"<figcaption>{inline(caption)}</figcaption>" if caption else ""
            out.blocks.append(
                f'<figure><img src="{html.escape(link_target(target))}" alt="{html.escape(alt)}" '
                f'width="1600" height="1000" loading="lazy" />{caption_html}</figure>'
            )
        elif stripped.startswith("|") and index + 1 < len(lines) and re.fullmatch(r"\|[\s:|-]+\|", lines[index + 1].strip()):
            flush()

            def cells(row):
                return [cell.strip() for cell in row.strip().strip("|").split("|")]

            head = "".join(f"<th>{inline(cell)}</th>" for cell in cells(stripped))
            rows = []
            index += 2
            while index < len(lines) and lines[index].strip().startswith("|"):
                rows.append("<tr>" + "".join(f"<td>{inline(cell)}</td>" for cell in cells(lines[index])) + "</tr>")
                index += 1
            index -= 1
            out.blocks.append(f'<div class="table"><table><thead><tr>{head}</tr></thead><tbody>{"".join(rows)}</tbody></table></div>')
        elif stripped.startswith(">"):
            flush()
            quoted = []
            while index < len(lines) and lines[index].strip().startswith(">"):
                quoted.append(re.sub(r"^\s*> ?", "", lines[index]))
                index += 1
            index -= 1
            kind = re.fullmatch(r"\[!(\w+)\]", quoted[0].strip())
            inner = Rendered()
            inner.ids = out.ids
            if kind and kind.group(1) in CALLOUTS:
                markdown("\n".join(quoted[1:]), anchors, inner)
                name = kind.group(1).lower()
                out.blocks.append(
                    f'<aside class="callout {name}"><div class="label-small">{CALLOUTS[kind.group(1)]}</div>{"".join(inner.blocks)}</aside>'
                )
            else:
                markdown("\n".join(quoted), anchors, inner)
                out.blocks.append(f"<blockquote>{''.join(inner.blocks)}</blockquote>")
        elif stripped.startswith(": ") and (paragraph or terms):
            if paragraph:
                terms.append((" ".join(paragraph), []))
                paragraph.clear()
            terms[-1][1].append(stripped[2:])
        elif stripped.startswith("- ") or ordered:
            tag = "ol" if ordered else "ul"
            if paragraph or terms or (items and tag != list_tag):
                flush()
            list_tag = tag
            items.append(ordered.group(1) if ordered else stripped[2:])
        elif items:
            items[-1] += " " + stripped
        elif terms and line.startswith(" "):
            terms[-1][1][-1] += " " + stripped
        else:
            if terms and not upcoming_term:
                flush()
            paragraph.append(stripped)
        index += 1
    flush()
    return out


def render(source, address, anchors=False):
    """The page at `address` from the Markdown file `source`, with the ids of
    its headings and the sections it links to kept for `check_section_links`."""
    first = len(SECTION_LINKS)
    rendered = markdown(source.read_text(encoding="utf8"), anchors)
    SECTION_LINKS[first:] = [(page or address, section, target, address) for page, section, target in SECTION_LINKS[first:]]
    PAGE_IDS[address] = rendered.ids
    return rendered


def check_section_links():
    missing = [f"{target} on {source}" for page, section, target, source in SECTION_LINKS if section not in PAGE_IDS.get(page, ())]
    if missing:
        raise SystemExit("Links to a section the page does not have: " + ", ".join(missing))


def set_content(head, attribute, value):
    """Sets the content of the one meta tag with `attribute` in `head`."""
    head, count = re.subn(
        rf'(<meta {re.escape(attribute)} content=")[^"]*', lambda match: match.group(1) + html.escape(value), head
    )
    if count != 1:
        raise ValueError(f"the page template has {count} meta tags with {attribute}")
    return head


def page(template, title, main, path, description=None, current=None, body_class=None):
    head_end = template.index("</head>")
    header = template[template.index("<header>"):template.index("</header>") + len("</header>")]
    footer = template[template.index("<footer>"):template.index("</footer>") + len("</footer>")]
    full_title = f"{title}, Vaultime"
    head = re.sub(r"<title>.*?</title>", f"<title>{html.escape(full_title)}</title>", template[:head_end])
    head = set_content(head, 'property="og:title"', full_title)
    if description:
        head = set_content(head, 'name="description"', description)
        head = set_content(head, 'property="og:description"', description)
    url = SITE_URL + path
    head = set_content(head, 'property="og:url"', url)
    if path.removeprefix("/") in UNLISTED:
        head = re.sub(r'\n\s*<link rel="canonical"[^>]*>', "", head)
        head += '  <meta name="robots" content="noindex" />\n'
    else:
        head = re.sub(r'(<link rel="canonical" href=")[^"]*', lambda match: match.group(1) + html.escape(url), head)
    # Anchors of the landing page live on the landing page.
    header = header.replace('href="#', 'href="/#')
    if current:
        header = header.replace(f'href="{current}"', f'href="{current}" aria-current="page"')
    body = f'<body class="{body_class}">' if body_class else "<body>"
    return f"{head}</head>\n{body}\n  {header}\n\n{main}\n\n  {footer}\n</body>\n</html>\n"


def release_headings(body):
    """The version headings of the changelog, as "0.8.0" with its day
    written out beside it."""

    def heading(match):
        anchor, version, day = match.groups()
        written = datetime.date.fromisoformat(day).strftime("%d %B %Y").lstrip("0")
        return f'<h2 id="{anchor}" class="version">{version} <span class="release-date">{written}</span></h2>'

    return re.sub(r'<h2 id="([^"]+)">(\d+\.\d+\.\d+) - (\d{4}-\d{2}-\d{2})</h2>', heading, body)


def text_page(template, title, body, path, description):
    main = f'  <main class="page">\n    <div class="wrap prose">\n{body}\n    </div>\n  </main>'
    return page(template, title, main, path, description)


def spoken_list(items):
    """Items as a sentence lists them, like "a, b and c"."""
    if len(items) == 1:
        return items[0]
    return ", ".join(items[:-1]) + " and " + items[-1]


def duration(minutes):
    """4h 05m with smaller units, as the app writes big numbers."""
    hours, rest = divmod(minutes, 60)
    if not hours:
        return f"{rest}<small>m</small>"
    return f"{hours}<small>h</small> {rest:02d}<small>m</small>"


def spoken_duration(minutes):
    """1 hour 15 minutes, as a screen reader says it."""
    hours, rest = divmod(minutes, 60)
    words = [f"{hours} hour{'' if hours == 1 else 's'}"] if hours else []
    if rest or not hours:
        words.append(f"{rest} minute{'' if rest == 1 else 's'}")
    return " ".join(words)


def time_figure():
    """The sample session as a bar of its active and idle parts, with what
    each kind of time means, for the landing page and the docs."""

    def clock(minutes):
        return f"{minutes // 60:02d}:{minutes % 60:02d}"

    total = sum(minutes for _, minutes, _ in TIME_FIGURE_PARTS)
    spent = {kind: sum(minutes for part, minutes, _ in TIME_FIGURE_PARTS if part == kind) for kind in ("active", "idle")}
    hour, minute = TIME_FIGURE_START
    start = hour * 60 + minute
    parts, notes, left = [], [], 0
    for kind, minutes, note in TIME_FIGURE_PARTS:
        width = 100 * minutes / total
        parts.append(f'<span class="{kind}" style="left: {left:.2f}%; width: {width:.2f}%"></span>')
        if note:
            # The note of the last part keeps to the right edge.
            place = ' class="end"' if left + width >= 100 - 1e-9 else f' style="left: {left + width / 2:.2f}%"'
            notes.append(f"<span{place}>{note} {minutes}m</span>")
        left += width
    stretches = ", then ".join(
        f"{'active' if kind == 'active' else (note or 'idle').lower()} for {spoken_duration(minutes)}"
        for kind, minutes, note in TIME_FIGURE_PARTS
    )
    label = (
        f"From {clock(start)} to {clock(start + total)}: {stretches}. "
        f"{spoken_duration(spent['active'])} active and {spoken_duration(spent['idle'])} idle "
        f"in {spoken_duration(total)}."
    )
    key = [
        ("runtime", "Runtime", total, "How long the game was open."),
        ("active", "Active", spent["active"], "The game in front and you at the keyboard, mouse or controller."),
        ("idle", "Idle", spent["idle"], "You were away, or the game sat in the background."),
    ]
    cells = "".join(
        f'<div class="part {kind}"><div class="part-name">{name}</div><div class="part-time">{duration(minutes)}</div>'
        f'<div class="part-what">{what}</div></div>'
        for kind, name, minutes, what in key
    )
    return (
        '<figure class="times">'
        '<div class="times-head"><span class="times-title">The whole evening went to <em class="velvet-static">Velvet Static</em></span>'
        f'<span class="mono times-when">{clock(start)} to {clock(start + total)}</span></div>'
        f'<div class="times-bar" role="img" aria-label="{html.escape(label)}">{"".join(parts)}</div>'
        f'<div class="times-notes" aria-hidden="true">{"".join(notes)}</div>'
        f'<div class="times-key">{cells}</div>'
        "</figure>"
    )


def trust_badges(text):
    """The trust labels a definition list names, as the badges the app shows."""
    return re.sub(
        r"<dt>(" + "|".join(TRUST_LABELS) + r")</dt>",
        lambda match: f'<dt><span class="badge {match.group(1).lower()}">{match.group(1)}</span></dt>',
        text,
    )


@functools.cache
def site_icons():
    return json.loads(SITE_ICONS.read_text(encoding="utf8"))


def icon_svg(name):
    """A line icon of the site, by its name in icons.json."""
    if name not in site_icons():
        raise SystemExit(f"icons.json has no icon {name}, add it to scripts/site-icons.mjs")
    return f'<svg class="icon" viewBox="0 0 24 24" aria-hidden="true">{site_icons()[name]}</svg>'


def icons(text):
    """Puts the line icon of each <!--icon:name--> in place."""
    return re.sub(r"<!--icon:([a-z0-9-]+)-->", lambda match: icon_svg(match.group(1)), text)


def launcher_mark_svg(key):
    """The mark or the line symbol of a launcher, as the app draws it."""
    marks = json.loads(LAUNCHER_MARKS.read_text(encoding="utf8"))
    if key in marks:
        return f'<svg viewBox="0 0 24 24" aria-hidden="true"><path d="{html.escape(marks[key])}"/></svg>'
    symbols = json.loads(LAUNCHER_SYMBOLS.read_text(encoding="utf8"))
    paths = "".join(f'<path d="{html.escape(d)}"/>' for d in symbols[key])
    return f'<svg class="line" viewBox="0 0 24 24" aria-hidden="true">{paths}</svg>'


def launcher_band():
    """The launchers of the landing page: each mark or symbol with its name,
    linked to its guide, and a line for the launchers without either."""
    marks = json.loads(LAUNCHER_MARKS.read_text(encoding="utf8"))
    symbols = json.loads(LAUNCHER_SYMBOLS.read_text(encoding="utf8"))
    shown = [key for key, _, _ in MARKED_LAUNCHERS]
    if sorted(shown) != sorted([*marks, *symbols]):
        raise SystemExit(f"MARKED_LAUNCHERS {sorted(shown)} differs from the marks and symbols {sorted([*marks, *symbols])}")
    tiles = []
    for key, name, guide in MARKED_LAUNCHERS:
        inner = f"{launcher_mark_svg(key)}<span>{html.escape(name)}</span>"
        if guide:
            tiles.append(f'<a class="launcher" href="{guide_url(guide)}">{inner}</a>')
        else:
            tiles.append(f'<div class="launcher">{inner}</div>')
    known = {source for _, entries in GUIDES_NAV for source, _ in entries}
    unknown = [guide for _, _, guide in MARKED_LAUNCHERS if guide and guide not in known]
    unknown += [guide for _, guide in UNMARKED_LAUNCHERS if guide and guide not in known]
    if unknown:
        raise SystemExit(f"the landing page's launchers name guides that do not exist: {', '.join(unknown)}")
    names = [
        f'<a href="{guide_url(guide)}">{html.escape(name)}</a>' if guide else html.escape(name)
        for name, guide in UNMARKED_LAUNCHERS
    ]
    others = spoken_list(names + ["the games in common game folders on every drive", "any game you add by hand"])
    grid = "\n".join(f"              {tile}" for tile in tiles)
    return (
        '          <div class="launcher-band">\n'
        f'            <div class="launchers">\n{grid}\n            </div>\n'
        f'            <p class="launchers-more">Also {others}.</p>\n'
        '            <p class="launchers-note">The names and marks belong to their owners.</p>\n'
        "          </div>"
    )


def landing_page(template):
    """The landing page with what search engines show about the app."""
    for marker in ("<!--launchers-->", "<!--times-->"):
        if marker not in template:
            raise SystemExit(f"index.html has no {marker}")
    template = icons(template.replace("<!--launchers-->", launcher_band()).replace("<!--times-->", time_figure()))
    description = html.unescape(re.search(r'<meta name="description" content="([^"]*)"', template).group(1))
    app = {
        "@context": "https://schema.org",
        "@type": "SoftwareApplication",
        "name": "Vaultime",
        "description": description,
        "applicationCategory": "UtilitiesApplication",
        "operatingSystem": "Windows, macOS, Linux, Android",
        "softwareVersion": json.loads(TAURI_CONFIG.read_text(encoding="utf8"))["version"],
        "url": f"{SITE_URL}/",
        "downloadUrl": f"{SITE_URL}/#download",
        "image": f"{SITE_URL}/social-preview.png",
        "screenshot": f"{SITE_URL}/screenshots/library.webp",
        "license": "https://www.gnu.org/licenses/gpl-3.0.html",
        "isAccessibleForFree": True,
        "offers": {"@type": "Offer", "price": "0", "priceCurrency": "EUR"},
        "author": {"@type": "Person", "name": "Dominik Schwimmbeck"},
        "sameAs": [REPO_URL],
    }
    # A data block, so the site's content security policy leaves it alone.
    data = json.dumps(app, indent=2).replace("</", "<\\/")
    block = f'  <script type="application/ld+json">\n{data}\n  </script>\n'
    head_end = template.index("</head>")
    return template[:head_end] + block + template[head_end:]


def sitemap():
    """Every page search engines may show, for sitemap.xml."""
    paths = ["/"]
    paths += [doc_url(source) for _, entries in DOCS_NAV for source, _ in entries]
    paths += [guide_url(source) for _, entries in GUIDES_NAV for source, _ in entries]
    paths += [f"/{name}" for name, _, _, _ in PAGES if name not in UNLISTED]
    urls = "".join(f"  <url><loc>{html.escape(SITE_URL + path)}</loc></url>\n" for path in paths)
    return f'<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">\n{urls}</urlset>\n'


# The styles, the script and the pictures a page links to, by their address.
ASSET_URL = re.compile(r'(?<=["\s,])(/(?:site\.css|site\.js|art/[^"\s,?#]+|screenshots/[^"\s,?#]+))(?=["\s,])')
# Characters of the content hash in an asset's address.
ASSET_VERSION_CHARS = 10

# The installers and the demo are no pages to show.
ROBOTS = f"""User-agent: *
Disallow: /downloads/
Disallow: /demo/

Sitemap: {SITE_URL}/sitemap.xml
"""


def docs_nav(current, nav=DOCS_NAV, url=doc_url):
    groups = []
    for group, entries in nav:
        links = "".join(
            f'<li><a href="{url(source)}"' + (' aria-current="page"' if source == current else "") + f">{html.escape(label)}</a></li>"
            for source, label in entries
        )
        groups.append(f'<div class="docs-nav-group"><div class="label-small">{html.escape(group)}</div><ul>{links}</ul></div>')
    return "".join(groups)


def docs_toc(sections):
    items = "".join(
        f'<li class="toc-{level}"><a href="#{anchor_id}">{html.escape(text)}</a></li>' for level, anchor_id, text in sections
    )
    return f"<ol>{items}</ol>"


def page_mark(source, url):
    """The mark of a page in its section's list: a guide's launcher or the
    icon of a page of the docs, or nothing."""
    if url is guide_url and source in GUIDE_MARKS:
        return launcher_mark_svg(GUIDE_MARKS[source])
    if url is doc_url and source in DOC_ICONS:
        return icon_svg(DOC_ICONS[source])
    return None


def check_page_marks(nav, url):
    """Fails the build when a page of the docs has no icon or a guide to a
    launcher no mark, or when the marks name a page that does not exist."""
    sources = [source for _, entries in nav for source, _ in entries if source != "index.md"]
    if url is doc_url and sorted(sources) != sorted(DOC_ICONS):
        raise SystemExit(f"DOC_ICONS {sorted(DOC_ICONS)} differs from the pages of the docs {sorted(sources)}")
    launcher_guides = [source for group, entries in nav if group == "Launchers" for source, _ in entries]
    if url is guide_url and sorted(launcher_guides) != sorted(GUIDE_MARKS):
        raise SystemExit(f"GUIDE_MARKS {sorted(GUIDE_MARKS)} differs from the guides to launchers {sorted(launcher_guides)}")


def docs_contents(pages, nav=DOCS_NAV, url=doc_url):
    """The overview's list of every page with its lead sentence and mark."""

    def card(source, label):
        mark = page_mark(source, url)
        opening = (
            f'<a class="docs-card with-mark" href="{url(source)}"><span class="docs-card-mark">{mark}</span>'
            if mark
            else f'<a class="docs-card" href="{url(source)}">'
        )
        return (
            f'{opening}<span class="docs-card-title">{html.escape(label)}</span>'
            f'<span class="docs-card-lead">{html.escape(pages[source].lead)}</span></a>'
        )

    groups = []
    for group, entries in nav:
        rows = "".join(card(source, label) for source, label in entries if source != "index.md")
        if rows:
            groups.append(f'<section class="docs-group"><h2 class="label-small">{html.escape(group)}</h2><div class="docs-cards">{rows}</div></section>')
    return "".join(groups)


def build_docs(template, nav=DOCS_NAV, folder=DOCS, url=doc_url, name="Docs", index_title="Documentation"):
    """The pages of one section of the site, the docs or the guides."""
    home = url("index.md")
    check_page_marks(nav, url)
    order = [(group, source, label) for group, entries in nav for source, label in entries]
    pages = {source: render(folder / source, url(source), anchors=True) for _, source, _ in order}
    for position, (group, source, label) in enumerate(order):
        rendered = pages[source]
        body = "\n".join(rendered.blocks).replace("<!--contents-->", docs_contents(pages, nav, url))
        body = body.replace("<!--times-->", time_figure())
        if url is doc_url and source == TRUST_LABELS_PAGE:
            body = trust_badges(body)
        if url is guide_url and source in GUIDE_MARKS:
            body = f'<div class="guide-mark">{launcher_mark_svg(GUIDE_MARKS[source])}</div>' + body
        sections = rendered.sections if len([s for s in rendered.sections if s[0] == 2]) >= TOC_MIN_SECTIONS else []
        pager = []
        if position > 0:
            _, previous, previous_label = order[position - 1]
            pager.append(f'<a class="prev" href="{url(previous)}"><span class="label-small">Previous</span><span class="pager-title">{html.escape(previous_label)}</span></a>')
        if position + 1 < len(order):
            _, following, following_label = order[position + 1]
            pager.append(f'<a class="next" href="{url(following)}"><span class="label-small">Next</span><span class="pager-title">{html.escape(following_label)}</span></a>')
        crumb = f'<div class="label-small crumb"><a href="{home}">{name}</a>' + (f" <span>/</span> {html.escape(group)}" if source != "index.md" else "") + "</div>"
        toc_side = ""
        if sections:
            toc_side = f'<aside class="docs-toc" aria-label="On this page"><div class="label-small">On this page</div>{docs_toc(sections)}</aside>'
            # Narrow windows get the section list right after the lead sentence.
            toc_inline = f'<details class="toc-inline"><summary class="label-small">On this page</summary>{docs_toc(sections)}</details>'
            at = body.find('<p class="lead">')
            end = body.find("</p>", at) + len("</p>") if at >= 0 else body.find("</h1>") + len("</h1>")
            body = body[:end] + toc_inline + body[end:]
        edit = f"{REPO_URL}/blob/main/docs/site/{folder.name}/{source}"
        links = docs_nav(source, nav, url)
        main = (
            '  <div class="docs' + (" has-toc" if sections else "") + '">\n'
            f'    <aside class="docs-side" aria-label="{name}">\n'
            f'      <details class="docs-menu"><summary><span class="label-small">{name}</span>'
            f'<span class="docs-menu-current">{html.escape(label)}</span></summary><nav>{links}</nav></details>\n'
            f'      <nav class="docs-nav">{links}</nav>\n'
            "    </aside>\n"
            '    <main class="docs-main">\n'
            f'      <article class="docs-article">\n{crumb}\n{body}\n      </article>\n'
            f'      <nav class="pager" aria-label="More pages">{"".join(pager)}</nav>\n'
            f'      <p class="edit"><a href="{edit}">Edit this page on GitHub</a></p>\n'
            "    </main>\n"
            f"    {toc_side}\n"
            "  </div>"
        )
        title = rendered.title if source != "index.md" else index_title
        target = OUT / home.strip("/") / ("" if source == "index.md" else source.removesuffix(".md")) / "index.html"
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(
            page(template, title, main, url(source), rendered.lead, home, "docs-page"), encoding="utf8", newline="\n"
        )


def build_demo():
    """The app's frontend with its made-up games under /demo, with the notices
    of the packages it ships."""
    node = shutil.which("node")
    if node is None:
        raise SystemExit("the demo needs Node.js")
    demo = OUT / "demo"
    subprocess.run(
        [node, str(DESKTOP / "node_modules/vite/bin/vite.js"), "build", "--base", "/demo/",
         "--outDir", str(demo), "--emptyOutDir", "--logLevel", "error"],
        cwd=DESKTOP, env={**os.environ, "VITE_MOCK_IPC": "1", "VITE_DEMO": "1"}, check=True,
    )
    subprocess.run(
        [node, str(ROOT / "scripts/third-party-notices.mjs"), "--frontend", str(demo / "third-party-notices.txt")],
        check=True, stdout=subprocess.DEVNULL,
    )
    shutil.copytree(DEMO_COVERS, demo / "covers")
    shutil.copytree(DEMO_SHOTS, demo / "shots")


def version_assets():
    """Gives the styles, the script and the pictures in each page an address
    that changes with their content, so a browser that kept an older copy
    gets the new one at once. The demo's files carry hashes from Vite."""
    versions = {}

    def versioned(match):
        url = match.group(1)
        if url not in versions:
            path = OUT / url.lstrip("/")
            digest = hashlib.sha256(path.read_bytes()).hexdigest()[:ASSET_VERSION_CHARS] if path.is_file() else None
            versions[url] = f"{url}?v={digest}" if digest else url
        return versions[url]

    for page in OUT.rglob("*.html"):
        if page.relative_to(OUT).parts[0] == "demo":
            continue
        text = page.read_text(encoding="utf8")
        page.write_text(ASSET_URL.sub(versioned, text), encoding="utf8", newline="\n")


def main():
    # Empties the folder instead of removing it, so a server running in it
    # keeps working on Windows.
    OUT.mkdir(exist_ok=True)
    for path in OUT.iterdir():
        if path.is_dir():
            shutil.rmtree(path)
        else:
            path.unlink()
    (OUT / "fonts").mkdir()
    for name, source in FONT_FILES.items():
        shutil.copyfile(source, OUT / "fonts" / name)
    shutil.copyfile(ICONS_LICENSE, OUT / "icons-LICENSE.txt")
    shutil.copytree(SCREENSHOTS, OUT / "screenshots")
    shutil.copytree(ART, OUT / "art")
    shutil.copyfile(SOCIAL_PREVIEW, OUT / "social-preview.png")
    for asset in ("site.css", "site.js"):
        shutil.copyfile(SITE / asset, OUT / asset)
    # Search Console verification files, served as they are.
    for verification in SITE.glob("google*.html"):
        shutil.copyfile(verification, OUT / verification.name)

    template = (SITE / "index.html").read_text(encoding="utf8")
    (OUT / "index.html").write_text(landing_page(template), encoding="utf8", newline="\n")
    for name, title, source, description in PAGES:
        body = "\n".join(render(source, f"/{name}").blocks)
        if name == "changelog.html":
            body = release_headings(body)
        (OUT / name).write_text(text_page(template, title, body, f"/{name}", description), encoding="utf8", newline="\n")
    build_docs(template)
    build_docs(template, GUIDES_NAV, GUIDES, guide_url, "Guides", "Playtime guides")
    check_section_links()
    build_demo()
    version_assets()
    (OUT / "sitemap.xml").write_text(sitemap(), encoding="utf8", newline="\n")
    (OUT / "robots.txt").write_text(ROBOTS, encoding="utf8", newline="\n")
    print("wrote", ", ".join(sorted(path.name for path in OUT.iterdir())))


if __name__ == "__main__":
    main()
