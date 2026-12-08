// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { BrowserRouter, MemoryRouter } from "react-router";
import { App } from "@/App";
import { AppProviders } from "@/AppProviders";
import { PhoneSetupGate } from "@/features/phone/PhoneSetup";
import { StartGate } from "@/features/shell/StartScreen";
import { DEMO } from "@/lib/demo";
import { PHONE } from "@/lib/platform";
import { getStartNotice, releaseWindowAtStart } from "@/lib/tauri";
import "./index.css";

if (import.meta.env.VITE_MOCK_IPC === "1") {
  await import("./dev/mock-ipc");
}

// A reload starts with no dialog that shows a secret, while the window may still be kept out of screenshots.
void releaseWindowAtStart().catch(() => {});

// A phone says in the page what the desktop shows in message boxes before its window opens.
const notice = PHONE ? await getStartNotice().catch(() => null) : null;

const app = (
  <AppProviders>
    <App />
  </AppProviders>
);
// The demo keeps its pages out of the address and the history of the website.
const routed = DEMO ? <MemoryRouter>{app}</MemoryRouter> : <BrowserRouter>{app}</BrowserRouter>;

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <StartGate notice={notice}>{PHONE ? <PhoneSetupGate>{routed}</PhoneSetupGate> : routed}</StartGate>
  </StrictMode>,
);
