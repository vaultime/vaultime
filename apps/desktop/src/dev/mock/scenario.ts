// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// What the preview shows, read from its address, or the fixed state of the demo.

import { DEMO } from "@/lib/demo";
import type { StartNotice } from "@/lib/types";

export const now = Date.now();
export const iso = (ms: number) => new Date(ms).toISOString();

/** The state of the demo: the made-up games, the bluish ground, no cloud. */
const DEMO_STATE = "mock=fictional&ground=midnight&cloud=off";
/** Corners of the demo's border, those of its frame on the website and of the screenshots. */
export const DEMO_FRAME_RADIUS_PX = 12;
/** Commands the demo answers with nothing besides every plugin's, as they would reach the system. */
export const LEFT_OUT_OF_DEMO = new Set([
  "open_artwork_file",
  "export_sessions",
  "save_share_image",
  "export_local_backup",
  "import_local_backup",
  "cloud_upload",
  "cloud_restore",
  "cloud_save_recovery_key",
  "restore_sync_backup",
  "set_sync_folder",
  "check_cloud_server",
  "set_window_size",
]);
/** Where the covers and screenshots are served, beside the page. */
export const ASSETS = import.meta.env.BASE_URL;

export const params = new URLSearchParams(DEMO ? DEMO_STATE : window.location.search);

if (DEMO) {
  // In a frame of the same site, scrolling an element into view scrolls the
  // website around it as well, so the demo scrolls only its own panels.
  Element.prototype.scrollIntoView = function scrollWithinDemo(this: Element, arg?: boolean | ScrollIntoViewOptions) {
    const options: ScrollIntoViewOptions = typeof arg === "object" ? arg : { block: arg === false ? "end" : "start" };
    let panel = this.parentElement;
    while (panel && !(panel.scrollHeight > panel.clientHeight && /auto|scroll/.test(getComputedStyle(panel).overflowY))) {
      panel = panel.parentElement;
    }
    const box = this.getBoundingClientRect();
    const view = panel?.getBoundingClientRect() ?? { top: 0, bottom: window.innerHeight, height: window.innerHeight };
    const offsets: Record<ScrollLogicalPosition, number> = {
      start: box.top - view.top,
      center: box.top - view.top - (view.height - box.height) / 2,
      end: box.bottom - view.bottom,
      nearest: box.top < view.top ? box.top - view.top : box.bottom > view.bottom ? box.bottom - view.bottom : 0,
    };
    const top = offsets[options.block ?? "start"];
    (panel ?? window).scrollBy({ top, behavior: options.behavior ?? "auto" });
  };
}

// ?camera=held: a camera another app holds, so the dialogs that scan a code
// show what helps, where a browser without a camera shows that it has none.
if (params.get("camera") === "held") {
  Object.defineProperty(navigator, "mediaDevices", {
    configurable: true,
    value: { getUserMedia: () => Promise.reject(new DOMException("Could not start video source", "NotReadableError")) },
  });
}
export const scenario = params.get("mock");
export const signedIn = params.get("cloud") === "1" || params.has("password");
export const takeoverPreview = params.get("takeover") === "1";
const BACKUP_SAVED = "2026-11-30 21:14";
const START_NOTICES: Record<string, StartNotice> = {
  asks: {
    kind: "asks",
    question: `Vaultime could not open its database. The file is not a database.\n\nIt can set the database aside and start from the newest automatic backup, saved ${BACKUP_SAVED}. Play recorded after that stays only in the database set aside.\n\nWhen another program may be using the file, quit and start Vaultime again later.`,
  },
  stopped: {
    kind: "stopped",
    message:
      "This Vaultime is older than the one that last used its data (it added 0019_phone_sessions). Install the newest Vaultime from https://vaultime.org and start it again.",
  },
  restored: {
    kind: "restored",
    note: `Vaultime started from the automatic backup of ${BACKUP_SAVED}.\n\nThe database it could not open is kept as /data/user/0/org.vaultime.app/vaultime.db.damaged-20261201T091500Z.`,
  },
};
// What a phone build of the preview says before the library, `start=asks`, `stopped` or `restored`.
let startTold: StartNotice | null = START_NOTICES[params.get("start") ?? ""] ?? null;

/** The start notices of the core: a start from a backup is told once, a problem until it is solved. */
export const mockStart = {
  notice(): StartNotice | null {
    const notice = startTold;
    if (notice?.kind === "restored") startTold = null;
    return notice;
  },
  restore(): StartNotice | null {
    if (startTold?.kind === "asks") startTold = START_NOTICES.restored;
    return mockStart.notice();
  },
};
