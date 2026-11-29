// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

/**
 * The demo on the website: the app with its sample data in a browser. It
 * leaves out what needs files, other PCs or the internet, so everything that
 * can be clicked stays in the page.
 */
// Only with the sample data, so a stray flag cannot hide controls in the app.
export const DEMO = import.meta.env.VITE_MOCK_IPC === "1" && import.meta.env.VITE_DEMO === "1";
