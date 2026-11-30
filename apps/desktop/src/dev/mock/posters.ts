// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// Posters drawn in the spirit of the sample games, their covers with ?posters=1.

interface PosterRidge {
  color: string;
  base: number;
  height: number;
  steps: number;
  smooth?: boolean;
}

interface PosterStyle {
  sky: string[];
  glow: [x: number, y: number, radius: number, color: string];
  disc?: [x: number, y: number, radius: number, color: string];
  ring?: [x: number, y: number, radius: number, color: string];
  peak?: [x: number, y: number, color: string];
  stars: number;
  ridges: PosterRidge[];
  lines: string[];
  font: string;
  ink: string;
  cards?: boolean;
  planets?: boolean;
}

export const POSTER_STYLES: Record<string, PosterStyle> = {
  "Elden Ring": {
    sky: ["#07060a", "#231b0c", "#4d3a12"],
    glow: [300, 330, 360, "rgba(255, 190, 80, 0.5)"],
    ring: [300, 330, 160, "#f3d27a"],
    stars: 30,
    ridges: [
      { color: "#2a2010", base: 620, height: 120, steps: 9 },
      { color: "#120e07", base: 720, height: 90, steps: 12 },
    ],
    lines: ["ELDEN RING"],
    font: "600 70px Georgia, serif",
    ink: "#f4e2ad",
  },
  "Hades II": {
    sky: ["#0d0518", "#33104a", "#6b1a4d"],
    glow: [400, 250, 300, "rgba(120, 255, 190, 0.32)"],
    disc: [400, 250, 74, "#dcffe9"],
    stars: 60,
    ridges: [
      { color: "#2a0d36", base: 600, height: 160, steps: 7 },
      { color: "#13061c", base: 700, height: 120, steps: 10 },
    ],
    lines: ["HADES II"],
    font: "700 92px 'Trebuchet MS', sans-serif",
    ink: "#e6ffd8",
  },
  Balatro: {
    sky: ["#2a0910", "#6f1222", "#1d4f58"],
    glow: [300, 420, 320, "rgba(255, 90, 90, 0.35)"],
    stars: 0,
    ridges: [{ color: "#0f2a30", base: 780, height: 40, steps: 6, smooth: true }],
    lines: ["BALATRO"],
    font: "400 104px Impact, sans-serif",
    ink: "#ffe9d2",
    cards: true,
  },
  "Hollow Knight": {
    sky: ["#050a14", "#16304c", "#3a5f86"],
    glow: [300, 320, 340, "rgba(190, 225, 255, 0.42)"],
    stars: 90,
    ridges: [
      { color: "#16263a", base: 560, height: 200, steps: 6 },
      { color: "#070d16", base: 690, height: 140, steps: 8 },
    ],
    lines: ["HOLLOW", "KNIGHT"],
    font: "600 72px Georgia, serif",
    ink: "#e9f0f8",
  },
  Celeste: {
    sky: ["#170e33", "#5c2a6e", "#ee8aa0"],
    glow: [300, 520, 320, "rgba(255, 170, 200, 0.4)"],
    stars: 120,
    peak: [330, 250, "#4a2670"],
    ridges: [{ color: "#1d1035", base: 720, height: 140, steps: 9 }],
    lines: ["CELESTE"],
    font: "300 86px 'Segoe UI', sans-serif",
    ink: "#ffffff",
  },
  "Stardew Valley": {
    sky: ["#2f7fd0", "#7cc3f0", "#d8f1ff"],
    glow: [450, 190, 220, "rgba(255, 236, 150, 0.55)"],
    disc: [450, 190, 58, "#fff0a0"],
    stars: 0,
    ridges: [
      { color: "#4f9d45", base: 560, height: 90, steps: 4, smooth: true },
      { color: "#2f6f34", base: 660, height: 70, steps: 5, smooth: true },
    ],
    lines: ["STARDEW", "VALLEY"],
    font: "700 76px 'Trebuchet MS', sans-serif",
    ink: "#fff6d4",
  },
  "Outer Wilds": {
    sky: ["#03020a", "#0b1230", "#24143f"],
    glow: [300, 430, 330, "rgba(255, 140, 60, 0.45)"],
    disc: [300, 430, 130, "#ff9440"],
    stars: 160,
    ridges: [],
    lines: ["OUTER", "WILDS"],
    font: "600 76px 'Segoe UI', sans-serif",
    ink: "#ffe2c6",
    planets: true,
  },
};
