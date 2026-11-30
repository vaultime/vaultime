// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// Serves the sample UI the layout checks open, the desktop build and the
// phone build each on its own port. A path without a file extension gets the
// page, as the app routes it, and a missing file is a 404 the page logs.
//
//   node layout/serve.mjs <desktop port> <phone port>

import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import { fileURLToPath } from "node:url";

const app = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const [desktopPort, phonePort] = process.argv.slice(2).map(Number);
const TYPES = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript",
  ".css": "text/css",
  ".woff2": "font/woff2",
  ".jpg": "image/jpeg",
  ".png": "image/png",
  ".webp": "image/webp",
  ".svg": "image/svg+xml",
  ".json": "application/json",
  ".txt": "text/plain; charset=utf-8",
  ".md": "text/markdown; charset=utf-8",
};

for (const [folder, port] of [
  ["dist-mock", desktopPort],
  ["dist-mock-phone", phonePort],
]) {
  const root = path.join(app, folder);
  if (!fs.existsSync(path.join(root, "index.html"))) {
    console.error(`${folder} is missing, build it with: bash ../../scripts/layout-check.sh build`);
    process.exit(1);
  }
  http
    .createServer((request, response) => {
      let pathname;
      try {
        pathname = decodeURIComponent(new URL(request.url ?? "/", "http://localhost").pathname);
      } catch {
        response.writeHead(400).end();
        return;
      }
      // Browsers ask for it by themselves, and the app has none.
      if (pathname === "/favicon.ico") {
        response.writeHead(204).end();
        return;
      }
      const wanted = path.join(root, pathname);
      const file = !path.extname(wanted) ? path.join(root, "index.html") : wanted;
      const inside = path.relative(root, file);
      if (inside.startsWith("..") || path.isAbsolute(inside) || !fs.existsSync(file) || !fs.statSync(file).isFile()) {
        response.writeHead(404).end();
        return;
      }
      response.writeHead(200, { "content-type": TYPES[path.extname(file)] ?? "application/octet-stream" });
      fs.createReadStream(file).pipe(response);
    })
    .listen(port, "localhost");
}
