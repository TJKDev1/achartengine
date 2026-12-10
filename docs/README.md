# AChartEngine docs

AChartEngine is a charting engine written in Rust, with a headless core and sandboxed WASM
plugins. These pages explain how it is built and how to work on it:

- [Design](DESIGN.md) describes the architecture and is the source of truth for it.
- [Glossary](GLOSSARY.md) defines the terms Design uses.
- [Style](STYLE.md) is how code, comments, docs and commit messages are written.
- [Contributing](CONTRIBUTING.md) covers setup, the checks CI runs and how changes land.
- [Decision records](adr/README.md) hold the larger decisions, one per page.

The [API reference](https://tjkdev1.github.io/achartengine/api/achart_core/) is the rustdoc
output for every crate in the workspace; the sidebar lists them.

The site is built with mdBook from this `docs/` folder, so each page is also readable on GitHub.
