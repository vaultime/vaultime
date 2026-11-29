// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { BrowserRouter, MemoryRouter } from "react-router";
import { App } from "@/App";
import { AppProviders } from "@/AppProviders";
import { DEMO } from "@/lib/demo";
import "./index.css";

if (import.meta.env.VITE_MOCK_IPC === "1") {
  await import("./dev/mock-ipc");
}

const app = (
  <AppProviders>
    <App />
  </AppProviders>
);

createRoot(document.getElementById("root")!).render(
  // The demo keeps its pages out of the address and the history of the website.
  <StrictMode>{DEMO ? <MemoryRouter>{app}</MemoryRouter> : <BrowserRouter>{app}</BrowserRouter>}</StrictMode>,
);
