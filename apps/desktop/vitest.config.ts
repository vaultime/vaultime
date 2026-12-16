// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { defineConfig } from "vitest/config";
import viteConfig from "./vite.config.ts";

// Every test runs in several time zones, so code that mixes up local and UTC
// days fails somewhere. West and east of UTC, a half hour offset, the date
// line and UTC itself.
const TIME_ZONES = [
  "Europe/Berlin",
  "America/Los_Angeles",
  "Asia/Kolkata",
  "Pacific/Auckland",
  "America/Sao_Paulo",
  "UTC",
];

// Logic tests of code that reads no date, time or clock, which one zone
// covers. A file whose code formats, parses, compares or counts days stays
// out of this list, or it loses the check in the other zones.
const ZONE_FREE = [
  "src/components/charts/heat-levels.test.ts",
  "src/dev/mock-art.test.ts",
  "src/dev/store-texts.test.ts",
  "src/features/cloud/credentials.test.ts",
  "src/features/cloud/scan.test.ts",
  "src/features/settings/paired-sync.test.ts",
  "src/lib/crop.test.ts",
  "src/lib/found-games.test.ts",
  "src/lib/game-metadata.test.ts",
  "src/lib/game-tint.test.ts",
  "src/lib/ipc-commands.test.ts",
  "src/lib/kept.test.ts",
  "src/lib/platform.test.ts",
  "src/lib/radio-group.test.ts",
  "src/lib/report.test.ts",
  "src/lib/search.test.ts",
  "src/lib/sessions.test.ts",
  "src/lib/settings.test.ts",
  "src/lib/shares.test.ts",
  "src/lib/still-blur.test.ts",
  "src/lib/tauri.test.ts",
  "src/lib/theme-boot.test.ts",
  "src/lib/theme.test.ts",
  "src/lib/utils.test.ts",
  "src/lib/whats-new.test.ts",
  "src/lib/words.test.ts",
];

// Only the path aliases come from the app's config, not its React and
// Tailwind plugins. Test files of one time zone share their modules to start
// faster, so a test must not leave stubs or other global state behind.
// Component tests (*.test.tsx) render pages with Testing Library in
// happy-dom, a browser-like document, in one time zone, each file with
// modules of its own, as they mock the core's commands. Each
// file gets a fresh VM context in a worker that stays, rather than a process
// of its own, which starts the files in about half the time. A VM context
// costs more memory, and an `instanceof` against a class of Node's own fails
// across contexts.
export default defineConfig({
  resolve: viteConfig.resolve,
  test: {
    isolate: false,
    // Styles stay out of tests, but a test may read a stylesheet as text.
    css: { include: [/\.css\?raw$/] },
    projects: [
      ...TIME_ZONES.map((zone) => ({
        extends: true,
        test: {
          name: zone,
          include: ["src/**/*.test.ts"],
          exclude: ZONE_FREE,
          setupFiles: ["src/test/setup.ts"],
          env: { TZ: zone },
        },
      })),
      {
        extends: true,
        test: {
          name: "any zone",
          include: ZONE_FREE,
          setupFiles: ["src/test/setup.ts"],
          env: { TZ: TIME_ZONES[0] },
        },
      },
      {
        extends: true,
        test: {
          name: "components",
          include: ["src/**/*.test.tsx"],
          environment: "happy-dom",
          pool: "vmForks",
          isolate: true,
          setupFiles: ["src/test/setup-dom.ts"],
          env: { TZ: TIME_ZONES[0] },
        },
      },
    ],
  },
});
