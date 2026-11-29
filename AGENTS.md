# AGENTS.md

Project guidance for any AI agent working on `ytmusic-tui` (Rust 2024, ratatui 0.30, crossterm, tokio, rustypipe, ratatui-image, rustfft, libpulse-simple, mpv JSON IPC). Run all tools through the dev shell: `nix develop -c <cmd>`.

## Done means green

A change is done only when every check passes. Never loosen lints, `deny.toml`, `clippy.toml` or `rustfmt.toml` to make them pass.

```sh
nix develop -c cargo fmt --all --check
nix develop -c cargo clippy --workspace --all-targets -- -D warnings
nix develop -c cargo test --workspace
nix develop -c cargo xtask lint
nix develop -c cargo machete
nix develop -c cargo deny check
```

`.githooks/pre-commit` (wired by the dev shell) runs all of the above plus a dev `cargo build`; never commit with `--no-verify`.

`cargo xtask lint` is the project's semantic linter, AST-based and deterministic (no types; names resolve through `use` items only). Suppress a finding only with `// lint-allow(rule): reason` on the offending line or the one above, and only when justified; an allow that suppresses nothing is itself an error.

|Rule|Enforces|
|---|---|
|`comment-without-why`|every comment and doc gives a reason (`because`/`since`/`so`/`otherwise`/`unless`/`in case`)|
|`redundant-doc` / `redundant-comment`|a doc, or any clause of it, made only of words from the item header; a comment made only of words from the next code line|
|`commented-out-code`, `todo-marker`|no dead code or TODO/FIXME/XXX/HACK in comments|
|`blocking-in-async`|no blocking std calls, `block_on`, `blocking_*`, std `.recv()` in async bodies, including `select!`/`join!` arms and format-style macro args|
|`forbidden-error-types`|no `Box<dyn std::error::Error>`; `anyhow` is banned in `deny.toml`|
|`credential-file-mode`|`src/auth.rs` creates files only via one `OpenOptions` chain with `.mode(0o600)`|
|`playback-cookies`|`src/player.rs` and `src/app/prefetch.rs` never mention cookies or `crate::auth`|
|`state-boundary`|`State` structs are named only in `app`, `ui`, `state.rs`, `main.rs`|
|`ui-state-write`|ui mutates only `list`/`scroll`/`cover` places rooted at the `state` parameter: borrow `&mut state.browse.list`, never `&mut state.browse`; narrow options with `.as_mut().map(\|a\| &mut a.list)`|

## Hard rules

- Comments are rare and say only **why** code exists, never what it does or how. Most code needs none; delete a comment rather than rephrase it.
  - Every comment and doc states its reason with `because`, `since`, `so`, `otherwise`, `unless` or `in case` (`comment-without-why`).
  - Bad: `/// Draw one frame`, `/// The play queue`, `// increment i`, `/// Char index into input`.
  - Good: `// mpv reports seconds as f64, so clamp in case a stale reply seeks past the end`.
- Strict lints live in `Cargo.toml` `[lints]` (clippy all+pedantic deny, nursery warn; unwrap/expect/panic/string_slice/allow_attributes denied). Use `#[expect(lint, reason = "...")]` only when truly justified; never `#[allow]`.
- Errors: `color_eyre::Result`; no panics.
- Never block the UI thread or an async task: long or blocking work goes to tokio tasks or `std::thread`.
- `mod_module_files` is denied: `src/ui.rs` + `src/ui/widget.rs`, never `mod.rs`.
- Playback never uses cookies (yt-dlp web clients need JS challenge solving); cookies are for rustypipe metadata only. Never persist them with `std::fs::write`; create with mode 0600.
- No new dependencies unless unavoidable.
- Visibility: plain `pub` inside modules, never `pub(crate)` (binary crate; `clippy::redundant_pub_crate` enforces it).

## Module map

| File | Responsibility |
|---|---|
| `src/main.rs` | entry point, terminal setup/teardown |
| `src/app.rs` (+ `src/app/*`) | event loop, key handling, orchestration; the only writer of `State` |
| `src/api.rs` | YouTube Music queries via rustypipe (unauthenticated) |
| `src/auth.rs` | cookie login/logout, validation, 0600 credential storage in `~/.config/ytmusic-tui`, `login`/`logout` CLI |
| `src/browsers.rs` | detects installed browsers (Firefox family incl. Zen/LibreWolf/Floorp, Chromium family) for cookie import |
| `src/player.rs` | mpv child process over JSON IPC |
| `src/art.rs` | cover download and `ratatui-image` protocol setup |
| `src/model.rs` | domain types (tracks, albums, artists, playlists) |
| `src/state.rs` | view model |
| `src/ui.rs` (+ `src/ui/*`) | ratatui rendering |
| `src/visualizer.rs` | audio capture, FFT, spectrum bands |
| `xtask/` | `cargo xtask lint` semantic linter |

## Contracts

- `state.rs` is the view model, written by app logic. UI reads it and may mutate only `ListState`s, scroll offsets and `cover` during draw.
- `ui::draw(frame: &mut ratatui::Frame<'_>, state: &mut State)` is called every frame (~30 fps).
- Visualizer: `Visualizer::spawn() -> Visualizer` never fails (captures `@DEFAULT_MONITOR@` via libpulse-simple, falls back to a synthetic spectrum). `fill(&mut self, out: &mut [f32], playing: bool)` writes smoothed 0..=1 log-spaced bands, low→high, into `out` (any length); when `!playing` they decay to 0. `is_live(&self) -> bool`. App keeps `state.spectrum` at 64 bands and sets `state.spectrum_live`; UI resamples to its width.
- Album art: `Picker::from_query_stdio()` after terminal init (fallback `Picker::halfblocks()`); cover URL size suffix `=wNNN-hNNN...` is rewritten to `=w544-h544`; decoded with `image`, stored as `picker.new_resize_protocol(img)` in `state.cover`; UI renders with `StatefulImage`.

## Keybindings

| Key | Action |
|---|---|
| `/` | focus search input (Enter submit, Esc leave) |
| Tab / Shift-Tab | cycle search kind (Songs/Albums/Artists/Playlists) |
| 1 / 2 / 3 / 4 | Search / Queue / Lyrics / Library view (Browse appears when opening album/playlist/artist) |
| Tab / Shift-Tab (Library) | cycle section: Liked / History / Playlists / Albums / Artists |
| L | account popup: log in by importing cookies from a browser, or log out |
| j k ↑ ↓, g G | move, top/bottom |
| Enter | song: play now; album/playlist/artist: open in Browse; in Browse: play list from here |
| a / A | add selected to queue / add all (Browse) |
| Esc / Backspace | back |
| Space | play/pause |
| n / p | next / previous |
| ← → | seek ∓5s |
| + / - | volume |
| s / r | shuffle / repeat cycle (Off→All→One) |
| R | start radio from selected (or current) track |
| o | toggle autoplay (radio when queue ends) |
| d, J / K | queue: remove, move down/up |
| ? | help overlay |
| q / Ctrl-C | quit |

## Visual direction

Modern, lightweight, beautiful. True-color gradients (Catppuccin-Mocha-like palette: mauve/pink/peach/sky accents on dark), rounded borders, generous padding, bold accent titles. Layout: header (logo + view tabs + status), main pane (search/browse/queue/lyrics) beside a "Now Playing" card with album art, title, artist/album; full-width visualizer (gradient mirrored spectrum bars plus a flowing braille wave); footer player bar with gradient progress, time, shuffle/repeat/autoplay/volume indicators. Animate via `state.tick`; loading spinners; toasts; centered help overlay; friendly empty states.
