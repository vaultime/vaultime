// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// The look of the preview: appearance settings, the background picture and the
// window's border.

import { DEMO } from "@/lib/demo";
import { coverAssets } from "@/dev/mock/covers";
import { coverFiles } from "@/dev/mock/library";
import { ASSETS, DEMO_FRAME_RADIUS_PX, params } from "@/dev/mock/scenario";

// Appearance: ?theme=dark|light|system, ?ground=vault|graphite|midnight|moss|umber|garnet,
// ?accent= a swatch name or a hex color without the #, ?bg=1 for a sample
// background picture or ?bg=cover for dist-mock/covers/1.jpg, ?dim= and
// ?blur= for its sliders, and ?text=115|130|150 for the text size. Changes on
// the settings page last until a reload.
export const appearanceValues = new Map<string, string>();
for (const [param, key] of [
  ["theme", "appearance_mode"],
  ["ground", "appearance_ground"],
  ["dim", "background_dim"],
  ["blur", "background_blur"],
  ["text", "text_size"],
]) {
  const value = params.get(param);
  if (value) appearanceValues.set(key, value);
}
const accentParam = params.get("accent");
if (accentParam) appearanceValues.set("appearance_accent", /^[0-9a-f]{6}$/i.test(accentParam) ? `#${accentParam}` : accentParam);

/** A dusk landscape, standing in for a picture of the player's. */
function samplePicture(): string {
  const svg = `<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 1600 1000' preserveAspectRatio='xMidYMid slice'>
    <defs><linearGradient id='sky' x1='0' y1='0' x2='0' y2='1'>
      <stop offset='0' stop-color='#1d2b64'/><stop offset='0.55' stop-color='#c2557a'/><stop offset='0.8' stop-color='#f8b26a'/>
    </linearGradient></defs>
    <rect width='1600' height='1000' fill='url(#sky)'/>
    <circle cx='1150' cy='560' r='120' fill='#ffd89b'/>
    <path d='M0 700 L260 480 L480 640 L760 380 L1040 620 L1300 460 L1600 640 L1600 1000 L0 1000Z' fill='#3b2a4f'/>
    <path d='M0 820 L340 640 L620 780 L900 600 L1220 800 L1600 700 L1600 1000 L0 1000Z' fill='#1b1430'/>
  </svg>`;
  return `data:image/svg+xml,${encodeURIComponent(svg)}`;
}

let backgroundPicture: string | null =
  params.get("bg") === "1" ? samplePicture() : params.get("bg") === "cover" ? `${ASSETS}covers/1.jpg` : null;

const frameRadius = DEMO ? DEMO_FRAME_RADIUS_PX : params.has("frame") ? Number(params.get("frame")) : null;
let windowBorder: HTMLDivElement | null = null;

/** A line around the page in the color Windows 11 gives the window's border. */
function drawWindowBorder(color: unknown) {
  if (frameRadius === null || typeof color !== "string") return;
  if (!windowBorder) {
    windowBorder = document.createElement("div");
    windowBorder.setAttribute("aria-hidden", "true");
    Object.assign(windowBorder.style, {
      position: "fixed",
      inset: "0",
      zIndex: "2147483647",
      pointerEvents: "none",
      border: "1px solid transparent",
      borderRadius: `${frameRadius}px`,
    });
    document.body.append(windowBorder);
  }
  windowBorder.style.borderColor = color;
}

// The cloud settings and the month whose recap was put away sit here, as
// set_setting below changes them.

/** The server of the last sign-in, which the forms of ?signin and ?signup need. */
export let cloudServerSetting: string | null = ["server", "signin", "signup"].some((key) => params.has(key))
  ? "https://vaultime.example.com"
  : null;
export let cloudBackupSetting: string | null = params.has("cloudfresh") ? null : params.get("cloud") === "off" ? "false" : "true";
export let monthRecapPutAwaySetting: string | null = null;

/** Answers the appearance commands, undefined for every other command. */
export function appearanceIpc(cmd: string, args: Record<string, unknown>): unknown {
  switch (cmd) {
    case "set_setting":
      if (String(args.key).startsWith("appearance_") || String(args.key).startsWith("background_")) {
        appearanceValues.set(String(args.key), String(args.value));
      }
      if (args.key === "cloud_backup") cloudBackupSetting = String(args.value);
      if (args.key === "cloud_server") cloudServerSetting = String(args.value);
      if (args.key === "month_recap_put_away") monthRecapPutAwaySetting = String(args.value);
      return true;
    case "get_background_image":
      return backgroundPicture;
    case "set_background_image":
      backgroundPicture = samplePicture();
      return backgroundPicture;
    case "set_background_from_game": {
      const cover = coverFiles ? coverAssets().find((asset) => asset.game_id === args.gameId) : undefined;
      backgroundPicture = cover?.image_url ?? samplePicture();
      return backgroundPicture;
    }
    case "clear_background_image":
      backgroundPicture = null;
      return true;
    case "set_window_look":
      drawWindowBorder((args.look as { border?: unknown } | undefined)?.border);
      return true;
    default:
      return undefined;
  }
}
