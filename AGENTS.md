# AGENTS.md

Project guidance for any AI agent working on `ytmusic-tui` (Rust 2024, ratatui 0.30, crossterm, tokio, rustypipe, ratatui-image, rustfft, rodio native playback). Run all tools through the dev shell: `nix develop -c <cmd>`.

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

`.githooks/pre-commit` (wired by the dev shell) runs all of the above (deny without fetching the advisory DB); never commit with `--no-verify`.

`cargo xtask lint` is the project's semantic linter, AST-based and deterministic; every finding fails it. What each rule catches, `cargo xtask measure <rule>`, and the fixtures are documented in [`xtask/README.md`](xtask/README.md). Suppress a finding only with `// lint-allow(rule): reason` placed directly above the line the finding is reported on (it also works trailing on that line), and only when justified; an allow that suppresses nothing is itself an error. Name numbers with a `const` (`magic-number`) and pass enums instead of bare `true`/`false` to this crate's functions (`bool-literal-arg`).

## Hard rules

- Comments are rare and say only **why** code exists, never what it does or how. Most code needs none. The "how" lives in names: of variables, extracted functions, constants and enums. When a comment lint fires, delete the comment; if the code is unclear without it, rename or extract a function.
  - A `//` comment states its reason with `because`, `since`, `so`, `otherwise`, `unless` or `in case` (`comment-without-why`). Docs are exempt from that, but must not restate the signature (`redundant-doc`).
  - Bad: `/// Draw one frame`, `/// The play queue`, `// increment i`, `// parse the header`.
  - Good: `// rodio seeks past the end only when the duration is unknown, so clamp in case it is`.
- Strict lints live in `Cargo.toml` `[lints]` (clippy all+pedantic deny, nursery warn; unwrap/expect/panic/string_slice/allow_attributes denied). Use `#[expect(lint, reason = "...")]` only when truly justified; never `#[allow]`.
- `unwrap`/`expect`/`panic` are denied in production code only; tests may use them (`allow-{unwrap,expect,panic}-in-tests` in `clippy.toml`). In a test, prefer `.expect("why")` and `let … else { panic!("…") }` over `unwrap_or_default()` or an early `return`, which make the test pass when the code fails. A test must be able to fail: if the code under test is broken, the test must fail, never return early or fall back to a default.
- Errors: `color_eyre::Result`; no panics in production code.
- Never block the UI thread or an async task: long or blocking work goes to tokio tasks or `std::thread`.
- `mod_module_files` is denied: `src/ui.rs` + `src/ui/widget.rs`, never `mod.rs`.
- Playback never uses cookies (yt-dlp web clients need JS challenge solving); cookies are for rustypipe metadata only. Never persist them with `std::fs::write`; create with mode 0600.
- No new dependencies unless unavoidable.
- Visibility: plain `pub` inside modules, never `pub(crate)` (binary crate; `clippy::redundant_pub_crate` enforces it).

## Module map

| File | Responsibility |
|---|---|
| `src/main.rs` | entry point, terminal setup/teardown |
| `src/app.rs` (+ `src/app/*`) | event loop, key handling, orchestration; the only writer of `Data` |
| `src/api.rs` | YouTube Music queries via rustypipe (unauthenticated) |
| `src/ytdlp.rs` | finds yt-dlp (PATH, then `~/.local/share/ytmusic-tui/bin`) or downloads the checksummed official build after asking, before the TUI starts |
| `src/auth.rs` | cookie login/logout, validation, 0600 credential storage in `~/.config/ytmusic-tui`, `login`/`logout` CLI |
| `src/browsers.rs` | detects installed browsers (Firefox family incl. Zen/LibreWolf/Floorp, Chromium family) for cookie import |
| `src/player.rs` (+ `src/player/stream.rs`) | native playback: rustypipe gives an instant head (its URLs stop serving past ~1 MB without a PO token), yt-dlp supplies the byte-identical rest; a tokio task keeps a ~30 s read-ahead window of ranged requests and seeks restart the decoder at a `sidx` fragment, rodio decodes and plays it on a dedicated audio thread |
| `src/art.rs` | cover download and `ratatui-image` protocol setup |
| `src/model.rs` | domain types (tracks, albums, artists, playlists, `LibrarySection`) |
| `src/state.rs` | view model: `Data` (written only by app) + `ViewState` (list selection, scroll, images) |
| `src/ui.rs` (+ `src/ui/*`) | ratatui rendering |
| `src/visualizer.rs` | FFT and spectrum bands over the PCM the player taps |
| `xtask/` | `cargo xtask lint` semantic linter |

## Contracts

- `state.rs` is the view model: `Data` is written by app logic only, `ViewState` holds list selection, scroll offsets and images. `ui::draw(frame: &mut ratatui::Frame<'_>, data: &Data, view: &mut ViewState)` is called every frame (~30 fps); the compiler enforces that the UI only mutates `ViewState`, and `cargo xtask lint` keeps that true: the UI may name `Data` only as `&Data` (`ui-mut-data`), and `ViewState` fields may only be `ListState`, `u16` or `Option<StatefulProtocol>` (`view-state-fields`).
- Visualizer: `Visualizer::new() -> Visualizer` never fails (analyses the PCM the player feeds through `Visualizer::tap()`, falls back to a synthetic spectrum while nothing has been tapped yet). `fill(&mut self, out: &mut [f32], playing: bool)` writes smoothed 0..=1 log-spaced bands, low→high, into `out` (any length); when `!playing` they decay to 0. `is_live(&self) -> bool`. App keeps `data.spectrum` at 64 bands and sets `data.spectrum_live`; UI resamples to its width.
- Album art: `Picker::from_query_stdio()` after terminal init (fallback `Picker::halfblocks()`); cover URL size suffix `=wNNN-hNNN...` is rewritten to `=w544-h544`; decoded with `image`, stored as `picker.new_resize_protocol(img)` in `view.cover`; UI renders with `StatefulImage`.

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

Modern, lightweight, beautiful. True-color gradients (Catppuccin-Mocha-like palette: mauve/pink/peach/sky accents on dark), rounded borders, generous padding, bold accent titles. Layout: header (logo + view tabs + status), main pane (search/browse/queue/lyrics) beside a "Now Playing" card with album art, title, artist/album; full-width visualizer (gradient mirrored spectrum bars plus a flowing braille wave); footer player bar with gradient progress, time, shuffle/repeat/autoplay/volume indicators. Animate via `data.tick`; loading spinners; toasts; centered help overlay; friendly empty states.
