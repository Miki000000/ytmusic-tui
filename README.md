# ytmusic-tui

A lightweight, beautiful YouTube Music player for your terminal.

## Features

- Search songs, albums, artists and playlists — no account needed
- Browse albums, playlists and artists; queue management with shuffle, repeat and autoplay radio
- Synced album art (Kitty/Sixel/iTerm2 with halfblocks fallback)
- Real-time audio visualizer (PulseAudio/PipeWire monitor) with gradient bars and a braille wave
- Lyrics view
- Optional Google login: Library with liked songs, history, playlists, albums, artists
- True-color Catppuccin-style theme, rounded borders, smooth animation

## Install

```sh
nix run github:Miki000000/ytmusic-tui
```

Development shell (Rust toolchain, mpv, yt-dlp, cargo-deny; installs the git hooks):

```sh
nix develop
cargo run --release
```

Without Nix: `cargo install --path .` with `mpv`, `yt-dlp`, `pkg-config`, `libpulse` and OpenSSL headers available; `mpv` and `yt-dlp` must be on `PATH` at runtime.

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

## Google account

Optional login imports browser cookies (OAuth device flow is intentionally unsupported: broken for YT Music since Aug 2025).

- Press `L` for a popup listing auto-detected browsers (Firefox family incl. Zen/LibreWolf/Floorp, Chromium family), or use the CLI: `ytmusic-tui login --browser <name>`, `ytmusic-tui login --cookies <file>`, `ytmusic-tui logout`.
- Cookies are validated, then stored with mode 0600 in `~/.config/ytmusic-tui`.
- Library view (`4`): Liked / History / Playlists / Albums / Artists, `Tab` cycles sections.
- Playback never uses cookies: yt-dlp web clients need JS challenge solving, so cookies only feed metadata.
- Known limits: default Google account only; under tmux album art falls back to halfblocks.

## Architecture

| Module | Role |
|---|---|
| `main`, `app` | terminal setup, event loop, key handling |
| `api` | YouTube Music queries via [rustypipe](https://crates.io/crates/rustypipe) |
| `auth`, `browsers` | cookie login, browser detection, credential storage |
| `player` | mpv child process controlled over JSON IPC |
| `art` | cover download and terminal image protocol via ratatui-image |
| `visualizer` | audio capture (libpulse) + FFT, synthetic fallback |
| `state`, `model` | view model and domain types |
| `ui` | ratatui rendering, reads `state` only |

## Development

Lints are strict (`[lints]` in `Cargo.toml`): clippy `all` + `pedantic` denied, `nursery` warned, and `unwrap`, `expect`, `panic`, string slicing and `#[allow]` are forbidden. Comments explain *why* only.

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check
cargo machete
cargo xtask lint
```

A pre-commit hook (`.githooks/pre-commit`, enabled automatically by `nix develop`) runs fmt and clippy. CI runs all of the above plus `nix build`.

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
