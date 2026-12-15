// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { ErrorLine } from "@/components/layout/ErrorLine";
import { PageRow, PageSection } from "@/components/layout/Page";
import { Button } from "@/components/ui/button";
import type { TrackingDiagnostics } from "@/lib/types";
import { DEVICE } from "@/lib/platform";

const FOREGROUND: Record<string, { title: string; description: string }> = {
  win32_api: { title: "Windows foreground window", description: "Read straight from Windows." },
  x11: { title: "X11 active window", description: "Read straight from X11." },
  macos_system: { title: "macOS frontmost app", description: "Read straight from macOS." },
  gamescope: {
    title: "gamescope focus",
    description: "Read from gamescope, which names the window in front, as in the Steam Deck's Game Mode.",
  },
};

/** The Wayland desktops that name the program of the window in front, by the core's label. */
const COMPOSITORS: Record<string, string> = {
  kwin_script: "KWin",
  hyprland_ipc: "Hyprland",
  sway_ipc: "Sway",
  niri_ipc: "niri",
};

/** The core's label of how it reads the window in front, alone or with X11 as in "x11+sway_ipc". */
function foregroundDetection(label: string): { title: string; description: string } {
  const plain = FOREGROUND[label];
  if (plain) return plain;
  const [x11, compositor] = label.startsWith("x11+") ? [true, label.slice("x11+".length)] : [false, label];
  const name = COMPOSITORS[compositor];
  if (!name) return FALLBACK;
  return x11
    ? { title: `${name} and X11`, description: `Read from ${name}, and from X11 for apps that run through XWayland.` }
    : { title: `${name} active window`, description: `Read from ${name}.` };
}

const IDLE: Record<string, { title: string; description: string }> = {
  win32_api: { title: "Windows last input", description: "The time since the last key press or mouse move." },
  x11_input: { title: "X11 input events", description: "The time since the last key press, click or mouse move." },
  x11: { title: "X11 idle timer", description: "The idle time X11 reports." },
  gnome_dbus: { title: "GNOME idle monitor", description: "The time since the last input, from GNOME." },
  wayland_idle: { title: "Wayland idle reports", description: "The time since the last input, from the Wayland desktop." },
  macos_input: { title: "macOS input timer", description: "The time since the last input, from macOS." },
  gamescope_input: {
    title: "gamescope input events",
    description: "Key presses, touches and mouse moves in gamescope's X11 windows, with the game's activity for the rest.",
  },
};

const CONTROLLERS: Record<string, { title: string; description: string }> = {
  xinput_hid: { title: "XInput and HID", description: "Xbox, PlayStation, Steam, Switch and other controllers count as input." },
  evdev: { title: "Controller devices", description: "Every connected controller counts as input." },
  game_controller: { title: "Game Controller framework", description: "The controllers macOS supports count as input." },
};

const NO_CONTROLLERS = { title: "Not read", description: "Only the keyboard and mouse count as input here." };

const FALLBACK = {
  title: "Game activity",
  description: "Not available here, so Vaultime goes by what the game does.",
};

/** The signals the tracker reads on this PC. */
export function DetectionSection({
  diagnostics,
  readError = null,
  onReadAgain,
  platform,
}: {
  diagnostics: TrackingDiagnostics | null;
  /** Why how Vaultime tracks could not be read, which shows in place of defaults. */
  readError?: string | null;
  onReadAgain?: () => void;
  /** The system's name, like "Windows". */
  platform: string;
}) {
  if (readError !== null) {
    return (
      <PageSection title="Detection" description={`How Vaultime tracks play on this ${DEVICE}.`}>
        <PageRow
          label="Tracking"
          hint={<ErrorLine as="span">Vaultime could not read how it tracks: {readError}</ErrorLine>}
        >
          <Button variant="outline" size="sm" onClick={onReadAgain}>
            Try again
          </Button>
        </PageRow>
      </PageSection>
    );
  }

  const foreground = foregroundDetection(diagnostics?.foreground_detection ?? "");
  const idle = IDLE[diagnostics?.idle_detection ?? ""] ?? FALLBACK;
  const controllers = CONTROLLERS[diagnostics?.controller_detection ?? ""];
  const pollSeconds = diagnostics?.poll_interval_seconds;

  return (
    <PageSection title="Detection" description={`How Vaultime tracks play on this ${DEVICE}.`}>
      <PageRow label="System">{platform}</PageRow>
      <PageRow label="Tracking">
        <span className="flex items-center gap-2">
          <span className={diagnostics?.running ? "size-2 rounded-full bg-accent" : "size-2 rounded-full bg-amber"} />
          {diagnostics?.running ? "Running" : "Stopped"}
        </span>
      </PageRow>
      <PageRow label="Which window is in front" hint={foreground.description}>
        <span className="text-soft">{foreground.title}</span>
      </PageRow>
      <PageRow label="Whether you are there" hint={idle.description}>
        <span className="text-soft">{idle.title}</span>
      </PageRow>
      <PageRow label="Controllers" hint={(controllers ?? NO_CONTROLLERS).description}>
        <span className="text-soft">
          {(controllers ?? NO_CONTROLLERS).title}
          {controllers && diagnostics && (
            <span className="text-faint tabular-nums">, {diagnostics.controllers_connected} connected</span>
          )}
        </span>
      </PageRow>
      {pollSeconds && (
        <PageRow label="Checks every">
          <span className="tabular-nums">{pollSeconds} s</span>
        </PageRow>
      )}
    </PageSection>
  );
}
