# achart (internal web build)

Internal lite web build of AChartEngine for the AChart website (`TJKDev1/achart-site`). The
package stays `"private": true` and is kept off npm until the plugin host runs in the browser
(#227, ADR 0068); its JS API may change between tags while `achart-site` is the only consumer.

## Installing in achart-site

Each `web-v<version>` GitHub release attaches `achart-<version>.tgz` and its SHA-256 checksum
(`achart-<version>.tgz.sha256`). Pin the tarball URL in `achart-site/package.json`:

```json
{
  "dependencies": {
    "achart": "https://github.com/TJKDev1/achartengine/releases/download/web-v0.1.0/achart-0.1.0.tgz"
  }
}
```

Run `pnpm install` in `achart-site` so `pnpm-lock.yaml` records the tarball's integrity hash (or
update the dependency directly with
`pnpm add https://github.com/TJKDev1/achartengine/releases/download/web-v0.1.0/achart-0.1.0.tgz`).

## Themes and Content Security Policy

Themes use the engine's theme file format (ADR 0060, ADR 0061). In Vite, import a `.toml` theme
file with `?raw` and pass it to `createChart` or `chart.setTheme`. Pass an array of layers, bottom
first, to layer overrides on top of a base theme, wrapping a base layer in `{ name, theme }` when a
higher layer references it by `base`:

```ts
import { createChart } from "achart";
import achartTheme from "./themes/achart.toml?raw";

const chart = await createChart(container, { theme: achartTheme });

chart.setTheme([
  { name: "achart", theme: achartTheme },
  { base: "achart", light: { "color.background": "#f5f2ec" } },
]);
```

`setTheme` returns any `ThemeWarning[]` reported by the theme resolver.

`dist/index.js` locates its WebAssembly module with
`new URL("./achart_lite_bg.wasm", import.meta.url)`. Vite copies `achart_lite_bg.wasm` as a static
asset, and the first `createChart` call loads and instantiates it once for all charts on the page.
Any page that sets a Content Security Policy must include `'wasm-unsafe-eval'` in `script-src` so
the browser can compile the module:

```text
Content-Security-Policy: script-src 'self' 'wasm-unsafe-eval';
```

Serve `.wasm` files with the `application/wasm` MIME type so `WebAssembly.instantiateStreaming`
compiles the response directly.

## Building, testing and releasing

Building locally requires the Rust toolchain with `wasm32-unknown-unknown`, `wasm-bindgen-cli` at
the exact `wasm-bindgen` version locked in `Cargo.lock`, Binaryen 134
(`bash scripts/install-binaryen.sh ~/.cargo/bin`), `gzip`, `jq`, and Node (see
`.github/workflows/ci.yml`). Set `ALLOW_BINARYEN_MISMATCH=1` for local development if another
`wasm-opt` version is installed; CI and releases always pin Binaryen 134.

From the repository root:

```sh
npm --prefix web ci
bash scripts/build-web.sh
bash scripts/check-web-size.sh
npm --prefix web run check
npm --prefix web test
```

Playwright smoke tests run across Chromium, Firefox and WebKit at 2× DPR. Install the browsers
once (`npm --prefix web exec -- playwright install chromium firefox webkit`), then run:

```sh
npm --prefix web run test:browser
```

To cut a tarball release, tag a commit on `main` whose CI passed with `web-v<semver>` (for example
`web-v0.1.0` or `web-v0.1.0-rc.1`) and push the tag:

```sh
git tag -a web-v0.1.0 -m "web-v0.1.0"
git push origin web-v0.1.0
```

The release workflow rejects tags that do not match `web-v<semver>`, builds the lite package, and
checks it against `scripts/check-web-size.sh`, `tsc` and the unit tests. It then stamps the tag
version into `web/package.json` for `npm pack` without committing it, checks the packed file list
and metadata, and creates a GitHub release (marked non-latest, or prerelease for `-` versions) with
`achart-<version>.tgz` and `achart-<version>.tgz.sha256`.
