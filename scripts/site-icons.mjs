// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// Writes docs/site/icons.json, the line icons the website draws, from the
// Lucide icons the app depends on. After npm ci in apps/desktop:
//
//   node scripts/site-icons.mjs
import { writeFileSync } from "node:fs";

/** The icons the website draws, by their Lucide names. */
const NAMES = [
  "palette", "timer", "bell-off", "tablet-smartphone", "house-wifi", "archive", "monitor",
  "laptop", "terminal", "smartphone", "rocket", "monitor-smartphone", "library-big", "book-open",
  "image", "badge-check", "file-lock", "layers", "server", "shield", "life-buoy", "gamepad-directional"
];

const icons = {};
for (const name of NAMES) {
  const module = new URL(`../apps/desktop/node_modules/lucide-react/dist/esm/icons/${name}.mjs`, import.meta.url);
  const { __iconData } = await import(module);
  icons[name] = __iconData.node
    .map(([tag, attributes]) => {
      const pairs = Object.entries(attributes)
        .filter(([key]) => key !== "key")
        .map(([key, value]) => `${key}="${value}"`);
      return `<${tag} ${pairs.join(" ")}/>`;
    })
    .join("");
}
writeFileSync(new URL("../docs/site/icons.json", import.meta.url), `${JSON.stringify(icons, null, 2)}\n`);
console.log(`wrote ${NAMES.length} icons`);
