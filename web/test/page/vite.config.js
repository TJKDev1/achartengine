// The test page's dev server: `npm run dev:test`, after `scripts/build-web.sh`. The page loads
// the built wrapper from `dist/`, as a bundler on the website will.

import { fileURLToPath } from "node:url";

import { defineConfig } from "vite";

const web = fileURLToPath(new URL("../..", import.meta.url));

export default defineConfig({
  root: fileURLToPath(new URL(".", import.meta.url)),
  server: {
    // The page imports `dist/` from outside its root.
    fs: { allow: [web] },
    // The machine is reached over Tailscale by its name.
    allowedHosts: ["tjks-macbook-pro", ".ts.net"],
  },
});
