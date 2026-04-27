# Koe

`Koe` is a Rust TUI Nostr client for posting and reading kind-1 text notes from a terminal.

The name is `koe` (`こえ`, voice).

## Features

- First-run key management with `nsec` generation or import
- Multi-relay timeline fetching with live updates via `nostr-sdk`
- Local read tracking so notes can be marked read or unread
- Inline composer for publishing new text notes
- Ghostty-backed content rendering for note/detail preview
- Clickable hyperlinks in the note preview pane when posts contain `http://` or `https://` URLs

## Run

This repo uses Hermit to pin tool versions, including `zig` for the default Ghostty renderer.

```bash
. ./bin/activate-hermit
```

Then run the app:

```bash
cargo run
```

To verify the Ghostty-backed renderer toolchain and feature wiring in one step:

```bash
./script/check-ghostty
```

On first run, `Koe` creates config under `~/.config/koe/` and stores:

- `config.json` for the secret key and relay list
- `read-state.json` for local read markers

## Key Bindings

- `j` / `k` move through the timeline
- `p` open the composer
- `Ctrl+S` publish the composed note
- `h` toggle between followed-authors-only and all notes
- `m` toggle the selected note read or unread
- `A` mark all visible notes as read
- `f` toggle unread-only filtering
- `r` refresh from relays
- `q` quit

## Ghostty Rendering

Ghostty rendering is enabled by default because the Rust Ghostty VT bindings require `zig` at build time and this repo now pins `zig` through Hermit.

```bash
. ./bin/activate-hermit
cargo run
```

URLs in note content are emitted as OSC 8 terminal hyperlinks, so supported terminals can open them directly from the preview pane.

`libghostty-vt` currently writes internal diagnostics directly to `stderr`, so `Koe` redirects that stream to `/tmp/koe-ghostty.log` while the Ghostty renderer is enabled. This keeps resize and parser diagnostics from splashing over the TUI.

## Relay Assessment

For this MVP, `Koe` connects directly to public relays instead of embedding a relay.

That is the right default for a client-first build:

- The outbox model is primarily a relay-selection and discovery strategy, not a requirement to ship a local relay server.
- A built-in relay adds persistence, access-control, moderation, storage, and sync complexity before it improves the reading or posting UX.
- Direct relay connections keep the client small and let us validate the UI, posting flow, and key handling first.

If `Koe` grows beyond MVP, the better next step is not a bundled relay. It is client-side outbox support: read authors from their advertised relay sets, write to preferred write relays, and keep the relay fanout logic inside the client.
