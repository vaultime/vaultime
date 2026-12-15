// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// The phone of the preview: usage access, its apps and the games picked from them.

import { ANDROID_LAUNCHER, DAY_MS } from "@/lib/constants";
import { addGame, allGames, liveGame } from "@/dev/mock/library";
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
/** Whether the line about play whose times were a guess was hidden. */
let guessHidden = false;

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
  // Holds back a few minutes of the first phone game, or of the game `live` names, as a read does right
  // after play, so the layout checks measure the bar about it. `waiting=0` holds nothing back, as the
  // store pictures ask. It also names two days of play whose times were a guess, until hidden, which
  // `clockguess=0` leaves out.
  read(): UsageRead {
    const counting = access && phoneGames().length > 0;
    const first = params.has("live") ? liveGame : phoneGames()[0];
    const waiting =
      counting && first && params.get("waiting") !== "0"
        ? [{ game_id: first.id, from_ms: now - 6 * 60_000, until_ms: now - 60_000, in_front_ms: 5 * 60_000 }]
        : [];
    const guessed = counting && params.get("clockguess") !== "0" && !guessHidden;
    return {
      sessions: 0,
      read_until_ms: counting ? (waiting[0]?.from_ms ?? now) : null,
      waiting,
      ...(guessed ? { clock_guess: { plays: [{ from_ms: now - 3 * DAY_MS, until_ms: now - 2 * DAY_MS }] } } : {}),
    };
  },
  hideGuess(): null {
    guessHidden = true;
    return null;
  },
};
