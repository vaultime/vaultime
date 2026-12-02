// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import type { ReactNode } from "react";
import { AppearanceProvider } from "@/features/appearance/AppearanceProvider";
import { AwayTimerProvider } from "@/features/away/AwayTimerProvider";
import { CloudSessionProvider } from "@/features/cloud/CloudSessionProvider";
import { LibraryProvider } from "@/features/library/LibraryProvider";
import { PairedSyncs } from "@/features/settings/PairedSyncs";
import { SettingsProvider } from "@/features/settings/SettingsProvider";
import { SyncFolderProvider } from "@/features/settings/SyncFolderProvider";
import { UpdateProvider } from "@/features/updates/UpdateProvider";
import { CAN, PHONE } from "@/lib/platform";

/** Every provider the pages read, in the order they depend on each other. */
export function AppProviders({ children }: { children: ReactNode }) {
  return (
    <SettingsProvider>
      <AppearanceProvider>
        <CloudSessionProvider>
          <LibraryProvider>
            <SyncFolderProvider>
              <AwayTimerProvider>
                <UpdateProvider>
                  {PHONE && CAN.pairDevices && <PairedSyncs />}
                  {children}
                </UpdateProvider>
              </AwayTimerProvider>
            </SyncFolderProvider>
          </LibraryProvider>
        </CloudSessionProvider>
      </AppearanceProvider>
    </SettingsProvider>
  );
}
