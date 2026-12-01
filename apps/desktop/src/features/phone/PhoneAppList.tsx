// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { Check, Loader2 } from "lucide-react";
import { DEVICE } from "@/lib/platform";
import type { PhoneApp } from "@/lib/types";
import { cn } from "@/lib/utils";

/** The apps to pick games from, each a row that turns its pick on and off. */
export function PhoneAppList({
  apps,
  picked,
  onToggle,
}: {
  apps: PhoneApp[] | null;
  picked: Set<string>;
  onToggle: (pkg: string) => void;
}) {
  if (!apps) {
    return (
      <p className="flex items-center gap-2 py-6 text-ui text-soft">
        <Loader2 className="size-4 animate-spin" />
        Looking at the apps on this {DEVICE}
      </p>
    );
  }
  if (apps.length === 0) {
    return <p className="py-6 text-ui text-soft">No app on this {DEVICE} calls itself a game.</p>;
  }
  return (
    <ul className="divide-y divide-rule">
      {apps.map((app) => {
        const on = app.in_library || picked.has(app.package);
        return (
          <li key={app.package}>
            <button
              type="button"
              disabled={app.in_library}
              aria-pressed={on}
              onClick={() => onToggle(app.package)}
              className="flex w-full items-center gap-3 px-1 py-3 text-left focus-visible:bg-raised focus-visible:outline-none disabled:opacity-60 pointer-coarse:min-h-12"
            >
              <span
                aria-hidden="true"
                className={cn(
                  "flex size-5 shrink-0 items-center justify-center rounded-md border",
                  on ? "border-accent bg-accent text-accent-ink" : "border-hairline",
                )}
              >
                {on && <Check className="size-3.5" strokeWidth={2.5} />}
              </span>
              <span className="min-w-0 flex-1 truncate text-row text-text">{app.label}</span>
              {app.in_library && <span className="label-small shrink-0">In library</span>}
            </button>
          </li>
        );
      })}
    </ul>
  );
}
