# ytmusic-tui

A lightweight, beautiful YouTube Music player for your terminal.

## Features

- Search songs, albums, artists and playlists — no account needed
- Browse albums, playlists and artists; queue management with shuffle, repeat and autoplay radio
- Synced album art (Kitty/Sixel/iTerm2 with halfblocks fallback)
- Real-time audio visualizer (analyses the audio being played) with gradient bars and a braille wave
- Lyrics view
- Optional Google login: Library with liked songs, history, playlists, albums, artists
- True-color Catppuccin-style theme, rounded borders, smooth animation

## Install

```sh
nix run github:Miki000000/ytmusic-tui
```

Development shell (Rust toolchain, yt-dlp, cargo-deny; installs the git hooks):

```sh
nix develop
cargo run --release
```

Without Nix: `cargo install --path .` with `pkg-config`, ALSA (`alsa-lib` headers) and OpenSSL headers available. At runtime `yt-dlp` is found on `PATH`; if it is missing, the first launch offers to download the official standalone build into `~/.local/share/ytmusic-tui/bin`.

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

- Press `L` for a popup listing auto-detected browsers (Firefox family incl. Zen/LibreWolf/Floorp, Chromium family), or use the CLI: `ytmusic-tui login --browser <name>`, `ytmusic-tui login --cookies <file>` (Netscape cookies.txt), `ytmusic-tui logout`.
- Cookies are validated, then stored with mode 0600 in `~/.config/ytmusic-tui`.
- Library view (`4`): Liked / History / Playlists / Albums / Artists, `Tab` cycles sections.
- Playback never uses cookies: yt-dlp web clients need JS challenge solving, so cookies only feed metadata.
- Known limits: default Google account only; under tmux album art falls back to halfblocks.

## Privacy: what we read from your browser

Login reads cookies natively (no yt-dlp). Everything we touch is in one file, [`src/auth/browser_cookies.rs`](src/auth/browser_cookies.rs), so you can verify these claims there.

- **Exactly these cookie names**, the const `YOUTUBE_MUSIC_COOKIES` (each has a reason comment in the source):
  - `SAPISID`: the key the request-signing header is computed from.
  - `SID`: Google's base session id, which the signature is checked against.
  - `APISID`: the legacy signing companion of `SAPISID`.
  - `__Secure-3PSID`: the secure-origin session id.
  - `__Secure-1PSIDTS`: the session timestamp token.
- **Host `.youtube.com` only.** The filter is in the SQL itself (`firefox_sql` / `chromium_sql`: `WHERE host = '.youtube.com' AND name IN (...)`), so other cookies are never even loaded into memory.
- **Read once, at login.** They are stored in `~/.config/ytmusic-tui/cookies.txt` (mode 0600, directory 0700), containing only those names.
- **Self-healing:** YouTube rotates these cookies while your browser is open, which invalidates the copy. So login also saves *which browser profile* you used (its label, e.g. `Zen · Default Profile`, in `~/.config/ytmusic-tui/source.txt`, 0600; never cookies). When the session expires, the app silently re-reads that same profile once. Chromium profiles that need your keyring are never read silently: you get the account popup instead.
- **Sent only to YouTube Music**, through [rustypipe](https://crates.io/crates/rustypipe), to read your library. Playback never uses them.
- **Never touched:** other sites' cookies, passwords, history, bookmarks.
- **How:** Firefox family (Firefox, Zen, LibreWolf, Floorp, Waterfox) is read from a private copy of `cookies.sqlite` in a 0700 temp dir that is deleted afterwards. Chromium family (Chromium, Chrome, Brave, Edge, Vivaldi, Opera) decrypts the values with the browser's own storage key; for newer profiles that key sits in your keyring (KWallet or Secret Service), so expect a one-time keyring permission prompt.

## Troubleshooting

The UI only shows short messages. The full error behind each one is appended to `~/.local/state/ytmusic-tui/ytmusic-tui.log` (mode 0600, truncated once it passes 1 MB), so attach that file when reporting a problem.

## Architecture

| Module | Role |
|---|---|
| `main`, `app` | terminal setup, event loop, key handling |
| `api` | YouTube Music queries via [rustypipe](https://crates.io/crates/rustypipe) |
| `auth`, `browsers` | cookie login, browser detection, credential storage |
| `player` | native playback: rustypipe starts the stream in ~150 ms, yt-dlp supplies the rest; a ~30 s read-ahead window, sidx-indexed seeking, rodio decoding on an audio thread |
| `art` | cover download and terminal image protocol via ratatui-image |
| `visualizer` | FFT over the PCM the player taps, synthetic fallback |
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

MIT. See [LICENSE](LICENSE).
