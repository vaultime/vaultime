// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// The phone of the preview: usage access, its apps and the games picked from them.

import { ANDROID_LAUNCHER } from "@/lib/constants";
import { addGame, allGames } from "@/dev/mock/library";
import { now, params } from "@/dev/mock/scenario";
import type { Game, PhoneApp, UsageRead } from "@/lib/types";

/** Made-up apps of the phone, the first four calling themselves games. */
const APPS: Omit<PhoneApp, "in_library">[] = [
  { package: "com.paperlantern.tidecall", label: "Tidecall", game: true },
  { package: "com.northpoint.emberatlas", label: "Ember Atlas", game: true },
  { package: "com.quietward.pocketbloom", label: "Pocket Bloom", game: true },
  { package: "com.brightfold.velocityrun", label: "Velocity Run", game: true },
  { package: "com.example.notes", label: "Notes", game: false },
  { package: "com.example.camera", label: "Camera", game: false },
  { package: "com.example.maps", label: "Maps", game: false },
  { package: "com.example.messages", label: "Messages", game: false },
];

// Off with `access=off` until the page opens Android's settings.
let access = params.get("access") !== "off";

function packageOf(game: Game): string | null {
  try {
    const metadata = JSON.parse(game.metadata_json) as { launcher_id?: string };
    return metadata.launcher_id ?? null;
  } catch {
    return null;
  }
}

function phoneGames(): Game[] {
  return allGames.filter((game) => game.launcher_source === ANDROID_LAUNCHER);
}

export const mockPhone = {
  access: () => access,
  openAccess() {
    access = true;
  },
  apps(): PhoneApp[] {
    const known = new Set(phoneGames().map(packageOf));
    return APPS.map((app) => ({ ...app, in_library: known.has(app.package) }));
  },
  add(apps: { package: string; label: string }[]): Game[] {
    return apps.map((app) => {
      const known = phoneGames().find((game) => packageOf(game) === app.package);
      if (known) return known;
      const game = addGame({ title: app.label, executable_path: null, install_folder: null, launcher_source: ANDROID_LAUNCHER });
      game.metadata_json = JSON.stringify({ launcher_id: app.package });
      return game;
    });
  },
  read(): UsageRead {
    return { sessions: 0, read_until_ms: access && phoneGames().length > 0 ? now : null };
  },
};
