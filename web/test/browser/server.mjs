// Minimal static HTTP server over Node's built-in `node:http` for browser smoke tests.
// Serves `web/dist/` and `web/test/browser/` from 127.0.0.1 on an ephemeral port.

import { readFile } from "node:fs/promises";
import { createServer } from "node:http";
import path from "node:path";
import { fileURLToPath } from "node:url";

const WEB_ROOT = path.resolve(fileURLToPath(new URL("../..", import.meta.url)));

const ALLOWED_PREFIXES = [
  path.join(WEB_ROOT, "dist") + path.sep,
  path.join(WEB_ROOT, "test", "browser") + path.sep,
];

const MIME_TYPES = new Map([
  [".html", "text/html; charset=utf-8"],
  [".js", "text/javascript; charset=utf-8"],
  [".mjs", "text/javascript; charset=utf-8"],
  [".wasm", "application/wasm"],
  [".css", "text/css; charset=utf-8"],
  [".json", "application/json; charset=utf-8"],
]);

/**
 * Starts a loopback static server on an ephemeral port and returns its base URL and shutdown handle.
 *
 * @returns {Promise<{ url: string; close(): Promise<void> }>}
 */
export async function startServer() {
  const server = createServer(async (req, res) => {
    try {
      const requestPath = decodeURIComponent(new URL(req.url ?? "/", "http://127.0.0.1").pathname);
      const filePath = path.resolve(WEB_ROOT, "." + requestPath);
      if (!ALLOWED_PREFIXES.some((prefix) => filePath.startsWith(prefix))) {
        res.writeHead(403, { "content-type": "text/plain; charset=utf-8" });
        res.end("forbidden");
        return;
      }
      const body = await readFile(filePath);
      const mime = MIME_TYPES.get(path.extname(filePath)) ?? "application/octet-stream";
      res.writeHead(200, { "content-type": mime });
      res.end(body);
    } catch (error) {
      if (error instanceof URIError) {
        res.writeHead(400, { "content-type": "text/plain; charset=utf-8" });
        res.end("bad request");
        return;
      }
      const code = error && typeof error === "object" && "code" in error ? error.code : undefined;
      if (code === "ENOENT" || code === "EISDIR") {
        res.writeHead(404, { "content-type": "text/plain; charset=utf-8" });
        res.end("not found");
        return;
      }
      res.writeHead(500, { "content-type": "text/plain; charset=utf-8" });
      res.end("internal error");
    }
  });

  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", () => {
      server.off("error", reject);
      resolve();
    });
  });

  const address = server.address();
  if (address === null || typeof address === "string") {
    throw new Error("expected a TCP address for the smoke-test server");
  }

  return {
    url: `http://127.0.0.1:${address.port}`,
    close() {
      server.closeAllConnections?.();
      return new Promise((resolve, reject) => {
        server.close((error) => (error ? reject(error) : resolve()));
      });
    },
  };
}
