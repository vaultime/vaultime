// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// The images of each game: sample covers, posters, the images the player added
// or deleted and the one in use as its cover.

import { fillView, toCrop } from "@/lib/crop";
import { drawCover, type MockArt, posterArt, sampleArt, shownAt } from "@/dev/mock/art";
import { allGames, coverFiles, coverFiles_ } from "@/dev/mock/library";
import { posterAsset } from "@/dev/mock/posters";
import { ASSETS, iso, now, params } from "@/dev/mock/scenario";
import type { CropRect, GameAssetView } from "@/lib/types";

/** One cover per sample game for ?mock=covers and ?mock=fictional, served from dist-mock/covers. */
export function coverAssets() {
  return allGames.flatMap((game) => {
    const file = coverFiles_.get(game.id);
    if (!file) return [];
    return {
      id: `asset-${game.id}`,
      game_id: game.id,
      asset_type: "cover",
      source: "scanned_local",
      file_path: `covers/${file}`,
      cache_path: null,
      hash: null,
      created_at: iso(now),
      ...shownAt(`${ASSETS}covers/${file}`),
      tint: null,
      is_preferred: true,
    };
  });
}

export const pickedCovers = new Map<string, { asset: GameAssetView; art: MockArt; crop: CropRect }>();

export function saveCover(gameId: string, art: MockArt, crop: CropRect) {
  preferredCovers.delete(gameId);
  pickedCovers.set(gameId, {
    art,
    crop,
    asset: {
      id: `picked-${gameId}`,
      game_id: gameId,
      asset_type: "cover",
      source: "user_picked",
      file_path: "C:/Users/you/Pictures/cover art.png",
      cache_path: null,
      hash: null,
      created_at: iso(now),
      ...shownAt(drawCover(art, crop)),
      tint: null,
      is_preferred: true,
    },
  });
  return gameAssets(gameId);
}

// Cover groups on a game page. ?covers=both gives each game images the player
// added and images Vaultime found, ?covers=added and ?covers=found only one
// kind.
const coverMix = params.get("covers");
export const deletedAssets = new Set<string>();
const mixedCovers = new Map<string, GameAssetView[]>();

function sampleCovers(gameId: string): GameAssetView[] {
  if (!coverMix) return [];
  let covers = mixedCovers.get(gameId);
  if (!covers) {
    const asset = (id: string, source: string, filePath: string, art: MockArt): GameAssetView => ({
      id: `${id}-${gameId}`,
      game_id: gameId,
      asset_type: "cover",
      source,
      file_path: filePath,
      cache_path: null,
      hash: null,
      created_at: iso(now),
      ...shownAt(drawCover(art, toCrop(fillView(art), art))),
      tint: null,
      is_preferred: false,
    });
    const added = [
      asset("added-logo", "user_picked", "C:/Users/you/Pictures/logo.png", posterArt("#1d1530", "#e8d6a6", "LOGO")),
      asset("added-photo", "user_picked", "C:/Users/you/Pictures/key art.jpg", sampleArt(true)),
    ];
    const found = [
      asset("found-steam", "steam_cache", "C:/Steam/appcache/librarycache/library_600x900.jpg", posterArt("#0f3b4a", "#9fe3f0", "STEAM")),
      asset("found-folder", "scanned_local", "C:/Games/Game/art/background.jpg", posterArt("#3a1f12", "#f0b45a", "ART")),
    ];
    covers = coverMix === "added" ? added : coverMix === "found" ? found : [...added, ...found];
    mixedCovers.set(gameId, covers);
  }
  return covers;
}

/** The image each game uses as its cover, once Use as cover picked one. */
export const preferredCovers = new Map<string, string>();

export function gameAssets(gameId: string): GameAssetView[] {
  const picked = pickedCovers.get(gameId)?.asset;
  const covers = coverFiles ? coverAssets().filter((asset) => asset.game_id === gameId) : posterAsset(gameId);
  const listed = picked ? [picked, ...covers.map((asset) => ({ ...asset, is_preferred: false }))] : covers;
  const kept = [...listed, ...sampleCovers(gameId)].filter((asset) => !deletedAssets.has(asset.id));
  const preferred = preferredCovers.get(gameId);
  const all = kept.some((asset) => asset.id === preferred)
    ? kept.map((asset) => ({ ...asset, is_preferred: asset.id === preferred }))
    : kept;
  // As in the core, one image is always the cover.
  if (all.length > 0 && !all.some((asset) => asset.is_preferred)) all[0] = { ...all[0], is_preferred: true };
  return all;
}

export function preferredAssets(): GameAssetView[] {
  return allGames.flatMap((game) => gameAssets(game.id).filter((asset) => asset.is_preferred));
}
