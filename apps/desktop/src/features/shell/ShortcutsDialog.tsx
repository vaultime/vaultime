// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { Fragment } from "react";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { CAN, MAC, shortcutLabel } from "@/lib/platform";
import { TABS } from "./places";
import { PLACE_KEYS, SHORTCUTS_KEY } from "./shortcuts";

interface Row {
  label: string;
  /** Each way to press it, as its keys read. */
  keys: string[];
}

/** The steps through the history a Mac takes from its browsers. */
const HISTORY: Row[] = MAC
  ? [
      { label: "Back", keys: [shortcutLabel("[")] },
      { label: "Forward", keys: [shortcutLabel("]")] },
    ]
  : [];

const GO_TO = {
  title: "Go to",
  rows: [
    ...TABS.map(({ place, label }) => ({ label, keys: [shortcutLabel(PLACE_KEYS[place])] })),
    { label: "Settings", keys: [shortcutLabel(PLACE_KEYS["page-settings"])] },
    ...HISTORY,
  ],
};

const GROUPS: { title: string; rows: Row[] }[] = [
  ...(CAN.openPlacesByKey ? [GO_TO] : []),
  {
    title: "Find",
    rows: [
      { label: "Search games, notes and pages", keys: [shortcutLabel("K")] },
      { label: "Find a game in the library", keys: [shortcutLabel("F")] },
    ],
  },
  {
    title: "Journal and stats",
    rows: [
      { label: "The week, month or year before", keys: ["[", "←"] },
      { label: "The week, month or year after", keys: ["]", "→"] },
    ],
  },
  { title: "Help", rows: [{ label: "These shortcuts", keys: [shortcutLabel(SHORTCUTS_KEY)] }] },
];

/** The keyboard shortcuts of the app, by what they do. */
export function ShortcutsDialog({ open, onOpenChange }: { open: boolean; onOpenChange: (open: boolean) => void }) {
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>Keyboard shortcuts</DialogTitle>
          <DialogDescription>
            {/* Settings in the app menu of a Mac takes the key from fields and menus. */}
            {MAC
              ? `All but ${shortcutLabel("K")}, ${shortcutLabel("F")} and ${shortcutLabel(",")} wait while a field, menu or dialog has the focus, and ${shortcutLabel(",")} waits only for a dialog other than the search.`
              : `All but ${shortcutLabel("K")} and ${shortcutLabel("F")} wait while a field, menu or dialog has the focus.`}
          </DialogDescription>
        </DialogHeader>
        <div className="flex flex-col gap-5">
          {GROUPS.map(({ title, rows }) => (
            <section key={title} aria-label={title}>
              <h3 className="label-small">{title}</h3>
              <dl className="mt-1 divide-y divide-rule">
                {rows.map(({ label, keys }) => (
                  <div key={label} className="flex min-h-10 items-center justify-between gap-4 py-1.5">
                    <dt className="min-w-0 text-ui text-soft">{label}</dt>
                    <dd className="flex shrink-0 items-center gap-1.5">
                      {keys.map((key, index) => (
                        <Fragment key={key}>
                          {index > 0 && <span className="text-meta text-faint">or</span>}
                          <kbd className="min-w-6 rounded-[5px] bg-glint/4 px-1.5 py-0.5 text-center font-mono text-fine text-text ring-1 ring-glint/12 ring-inset">
                            {key}
                          </kbd>
                        </Fragment>
                      ))}
                    </dd>
                  </div>
                ))}
              </dl>
            </section>
          ))}
        </div>
      </DialogContent>
    </Dialog>
  );
}
