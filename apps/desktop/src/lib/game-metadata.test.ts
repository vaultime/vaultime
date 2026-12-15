// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";
import type { Game } from "@/lib/types";
import { isFavorite, isStandIn, stepsAside } from "./game-metadata";

function game(metadata: string): Game {
  return {
    id: "client",
    title: "Client",
    executable_path: null,
    install_folder: null,
    launcher_source: null,
    metadata_json: metadata,
    is_hidden: false,
    created_at: "",
    updated_at: "",
    origin_device_id: null,
  };
}

describe("stepsAside", () => {
  it("reads switch from metadata", () => {
    expect(stepsAside(game('{"steps_aside":true}'))).toBe(true);
    expect(stepsAside(game("{}"))).toBe(false);
    expect(stepsAside(game("not json"))).toBe(false);
  });

  it("reads stand-in from metadata", () => {
    expect(isStandIn(game('{"stand_in":true}'))).toBe(true);
    expect(isStandIn(game('{"favorite":true}'))).toBe(false);
    expect(isStandIn(game("not json"))).toBe(false);
  });

  it("reads favorite from metadata", () => {
    expect(isFavorite(game('{"favorite":true,"steps_aside":true}'))).toBe(true);
    expect(isFavorite(game('{"favorite":"yes"}'))).toBe(false);
    expect(isFavorite(game('{"steps_aside":true}'))).toBe(false);
  });
});
