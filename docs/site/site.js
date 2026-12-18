// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// Shows the released version next to the downloads. Without a latest.json the
// downloads of this site are missing, so it says so and hides their buttons,
// which would lead nowhere, while the GitHub ones stay, and it hides the card of a
// platform the released version has no update for. Any other failure only
// leaves out the version line, because the buttons may still work.
(async () => {
  const status = document.getElementById("release");
  if (!status) return;
  try {
    const response = await fetch("/downloads/latest.json", { cache: "no-cache" });
    if (response.status === 404) {
      status.textContent = "The downloads on this site are not available right now. The releases on GitHub have the same installers.";
      document.querySelectorAll("#download [data-from-site]").forEach((row) => {
        row.hidden = true;
      });
      status.hidden = false;
      return;
    }
    if (!response.ok) return;
    const latest = await response.json();
    // A download that came after the released version, as the Mac's did,
    // waits for the release that brings it.
    document.querySelectorAll("#download [data-platform]").forEach((card) => {
      card.hidden = !latest.platforms?.[card.dataset.platform];
    });
    const released = latest.pub_date
      ? new Date(latest.pub_date).toLocaleDateString("en-GB", { day: "numeric", month: "long", year: "numeric" })
      : null;
    status.textContent = released ? `Version ${latest.version}, out since ${released}.` : `Version ${latest.version}.`;
    status.hidden = false;
  } catch {
    // A network error or a broken latest.json leaves the version line hidden.
  }
})();

// Puts the app itself with its made-up games in place of the picture of Home
// when asked, and the picture back with the next click. The frame may neither
// leave the page nor open windows. Narrow screens keep the picture, as the
// app needs a window of its smallest size.
(() => {
  const demo = document.querySelector(".demo");
  const shot = document.querySelector(".shot");
  const picture = shot?.querySelector("img");
  const toggle = demo?.querySelector("button");
  if (!demo || !picture || !toggle) return;
  const offer = toggle.textContent;
  let frame = null;
  toggle.addEventListener("click", () => {
    if (frame) {
      frame.remove();
      frame = null;
      picture.hidden = false;
      toggle.textContent = offer;
      return;
    }
    frame = document.createElement("iframe");
    frame.src = "/demo/";
    frame.title = "Vaultime with made-up games";
    frame.setAttribute("sandbox", "allow-scripts allow-same-origin allow-forms");
    picture.hidden = true;
    shot.append(frame);
    toggle.textContent = "Show the picture again";
    frame.focus();
  });
  demo.hidden = false;
})();

// Fills the header of the landing page once the page scrolls under it, which
// at the top lets the vista through.
(() => {
  const header = document.querySelector(".landing header");
  if (!header) return;
  const fill = () => header.classList.toggle("filled", window.scrollY > 0);
  document.addEventListener("scroll", fill, { passive: true });
  fill();
})();

// Marks the section of a documentation page that is in view in its list of
// sections.
(() => {
  const links = [...document.querySelectorAll(".docs-toc a")];
  if (links.length === 0) return;
  const headings = links.map((link) => document.getElementById(link.hash.slice(1))).filter(Boolean);
  const mark = () => {
    // A heading counts as reached once it passes the top quarter of the window.
    const line = window.innerHeight / 4;
    let current = headings[0];
    for (const heading of headings) {
      if (heading.getBoundingClientRect().top <= line) current = heading;
    }
    const atEnd = window.innerHeight + window.scrollY >= document.documentElement.scrollHeight - 2;
    if (atEnd) current = headings[headings.length - 1];
    for (const link of links) link.classList.toggle("active", link.hash === `#${current.id}`);
  };
  document.addEventListener("scroll", mark, { passive: true });
  mark();
})();
