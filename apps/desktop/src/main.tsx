// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { BrowserRouter, MemoryRouter } from "react-router";
import { AppearanceProvider } from "@/features/appearance/AppearanceProvider";
import { AwayTimerProvider } from "@/features/away/AwayTimerProvider";
import { CloudSessionProvider } from "@/features/cloud/CloudSessionProvider";
import { LibraryProvider } from "@/features/library/LibraryProvider";
import { SettingsProvider } from "@/features/settings/SettingsProvider";
import { SyncFolderProvider } from "@/features/settings/SyncFolderProvider";
import { UpdateProvider } from "@/features/updates/UpdateProvider";
import { App } from "@/App";
import { DEMO } from "@/lib/demo";
import "./index.css";

if (import.meta.env.VITE_MOCK_IPC === "1") {
  await import("./dev/mock-ipc");
}

const app = (
  <SettingsProvider>
    <AppearanceProvider>
      <CloudSessionProvider>
        <LibraryProvider>
          <SyncFolderProvider>
            <AwayTimerProvider>
              <UpdateProvider>
                <App />
              </UpdateProvider>
            </AwayTimerProvider>
          </SyncFolderProvider>
        </LibraryProvider>
      </CloudSessionProvider>
    </AppearanceProvider>
  </SettingsProvider>
);

createRoot(document.getElementById("root")!).render(
  // The demo keeps its pages out of the address and the history of the website.
  <StrictMode>{DEMO ? <MemoryRouter>{app}</MemoryRouter> : <BrowserRouter>{app}</BrowserRouter>}</StrictMode>,
);
