# 0023: An open-source app on a public desktop host

- Status: accepted
- Date: 2026-12-03
- Issue: none
- Supersedes: [ADR 0006](0006-app-in-its-own-repo.md)

## Context

ADR 0006 put the full app in a private repo, `TJKDev1/achart-app`, for two reasons: we hadn't
decided how the app would be licensed, and GitHub Actions minutes are limited on private repos.
It kept a small reference app here to dogfood the plugin API.

Three problems have shown up since. Milestone M4 grew the reference app into a full desktop app
(#56 to #63), while the private app planned its own copy of the same host. The permission
prompt, key entry and order confirmation (#166) were planned for the private app's host, yet
users most need to audit that code before they hand over exchange keys, and it most needs
fuzzing and mutation tests. And ADR 0006's rule, "code useful outside the app belongs in the
engine", fits almost everything, so it couldn't settle where a piece of code goes.

The app will now be open source, which removes both reasons for ADR 0006: the licence is
decided, and public repos get Actions minutes for free.

## Options

1. **Keep ADR 0006**, and only change the app's licence. Two desktop hosts still get written, and
   the trust screens stay outside the engine.
2. **One repo for the engine and the app.** An engine change and its use land in one commit. The
   engine's permissive licence and the app's would then share a repo, and the engine would carry
   a trading app inside a project whose principle 3 says nothing assumes markets.
3. **A public desktop host in the engine, and the app as an open-source product on top.** The
   engine gets a native host crate that every desktop app on the engine needs. The reference app
   shrinks to a demo of that crate, and the app keeps the product. The engine repo takes on UI
   code, and an app can restyle the trust screens only through theme tokens.

## Decision

Option 3.

**Where code goes.** Code goes in the engine when a second app on the engine would otherwise
have to write it again. Code that decides how AChart looks or which markets it trades on goes in
the app. When neither test settles it, the code starts in the app and moves to the engine once a
second app needs it.

**The host crate.** A native crate, `achart-desktop`, holds what every desktop app on the engine
needs and nothing about how the app looks: the window and event loop, the wasmtime runtime, the
real network, storage and keychain I/O behind `achart-host`'s backends, opening and saving
workspaces, installing plugins, and the trust screens. Those are the permission prompt, the
plugin manager, key entry, order confirmation, safe mode and the panic button. They have a plain
layout and take their colours and fonts from the theme tokens (#100), so an app can make them
match its brand but can't change what they do or show. Like the frontend, `achart-desktop` and
the demo are native only and stay out of the wasm32 checks (D1). Which crates `achart-desktop`
may depend on is still open; it gets decided when the crate is created, in
`scripts/check-layering.sh`.

**The reference app** is renamed the demo (`demo/`) and becomes a small binary:
`achart-desktop`, a plain shell plugin and the example plugins. It proves the host works and stays unpolished on purpose. The real app is
what tests the plugin API by use before v0.1 fixes it.

**The app** (`TJKDev1/achart-app`) is licensed GPL-3.0 and will be made public. It holds the
product: the shell and panel plugins, the brand and theme, exchange and broker plugins, the home
page, onboarding, installers and the updater. It depends on the engine through its public API
alone, as ADR 0006 required. Its licence adds a permission under GPL-3.0 section 7: plugins it
loads through the plugin API may use any licence, so a plugin made for the app doesn't have to
be GPL.

**ChartScript**, the app's scripting language, gets its own public repo under MIT OR Apache-2.0,
so other projects can embed it. It assumes bars and markets, so it doesn't belong in the engine.

**The engine's licence stays MIT OR Apache-2.0** (D10), so plugins and apps of any licence can
use it.

## Consequences

- M4 is renamed "Desktop host". Its issues split by the rule above: workspaces (#56), plugin
  installs and grants (#59), several windows (#131) and order confirmation (#166) stay in the
  engine. The source and symbol picker (#57), the indicator menu (#58) and installers (#63) move
  to the app, with the live data source (#62), which becomes the app's exchange plugins. Layouts
  (#60) and settings, themes and keybindings (#61) split into a mechanism here and a UI in the
  app.
- Public repos get Actions minutes for free, so the app's CI no longer has to stay small once it's
  public. Mutation tests and the slowest checks still run locally, as before.
- Before the app repo goes public, its history is checked for material that must stay private.
- The app's `CLAUDE.md` and README follow this ADR when the repo goes public.
