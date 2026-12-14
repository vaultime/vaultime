// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { FolderOpen, type LucideIcon, PenLine, Store } from "lucide-react";
import { ANDROID_LAUNCHER } from "@/lib/constants";
import { BY_HAND } from "@/lib/launchers";
import { FOLDER_SCAN } from "@/lib/links";
import { ANDROID_ROBOT } from "./android-robot";
import LAUNCHER_MARKS from "./launcher-marks.json";

// One-color marks from Simple Icons 16.38.0 (CC0-1.0) in launcher-marks.json,
// drawn on a 24 unit square, which the website draws too, and the Android
// robot under its own terms. The names and marks belong to their owners.
const MARKS: Record<string, string> = { [ANDROID_LAUNCHER]: ANDROID_ROBOT, ...LAUNCHER_MARKS };

/** Marks drawn with lines, for what no launcher brand names. */
const LINE_MARKS: Record<string, LucideIcon> = {
  [FOLDER_SCAN]: FolderOpen,
  [BY_HAND]: PenLine,
};

/**
 * A launcher's mark in the current color: the Android robot for the games of
 * a phone, a folder for games found in a folder, a pen for those added by
 * hand.
 */
export function LauncherMark({ launcher, className }: { launcher: string; className?: string }) {
  const path = MARKS[launcher];
  if (path) {
    return (
      <svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true" className={className}>
        <path d={path} />
      </svg>
    );
  }
  const Icon = LINE_MARKS[launcher] ?? Store;
  return <Icon aria-hidden="true" className={className} strokeWidth={1.75} />;
}
