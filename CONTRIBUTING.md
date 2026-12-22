# Contributing

Bug reports, platform testing and focused improvements are welcome. Ember has tested install and launch support only for Chaos Zero Nightmare; Epic Seven is experimental (installs and launches in our tests, but uses XIGNCODE3). See "Adding a game" for how further games are added.

## Report a problem

Please include:

- Ember version and package type.
- Operating system and architecture; Wine version and runner on Linux.
- Steps to reproduce, expected behavior and the exact visible error.
- A screenshot or a short sanitized log if useful.

Do not include QR codes, account tokens, cookies or private authentication captures. Handle suspected credential exposure as described in [SECURITY.md](SECURITY.md).

## Make a change

1. Describe the problem in an issue, especially for a substantial change.
2. Keep pull requests focused and explain the resulting behavior.
3. Follow the existing Rust and React/TypeScript patterns.
4. Keep English and Spanish UI text in sync (see below).
5. Run the relevant checks in [Building](docs/BUILDING.md) and state which environments were tested.

Do not claim platform or game compatibility based only on a successful compilation. Tests should use synthetic account data, never real credentials. Do not commit generated packages, local prefixes or research captures.

## Translations and engine messages

UI text lives in `src/locales/en.json` and `src/locales/es.json`: flat objects keyed by dotted camelCase semantic keys grouped by area (`library.title`, `settings.saved`, `errors.stove.maintenance`). Add every key to both files with the same `{param}` placeholders, then use it as `t("area.name", { param })`. Never use the text itself as a key.

The engine (Rust) never sends display prose. Errors and warnings are `{"key": "...", "params": {...}}` objects: `Error::new("errors.area.name")`, `Error::with(key, json!({...}))` and `require(condition, "errors.area.name")` in Rust, rendered by `localize()` in the UI. Add the key to both catalogs; `npm run test:ui` fails if the engine references a key that is missing from `en.json`. Enumerations such as update actions or news categories are sent as stable ids and translated under `updates.action.<id>` and `news.category.<id>`.

STOVE envelope codes are mapped to keys in a single table in `engine/rust/src/auth.rs`; what each code means is in [docs/STOVE_ERROR_CODES.md](docs/STOVE_ERROR_CODES.md). The server's own message text is never shown.

## Adding a game

Every per-game value lives in one compiled-in file, `games/catalog.json`. The engine (`engine/rust/src/games.rs`), the native protocol crate (`engine/native-protocol`), the desktop shell (`src-tauri`) and the UI (`src/games.ts`) all embed it at build time; nothing is loaded at runtime. Network allowlists are derived from it and never widened by hand: the `/gc/v1.4/check/<stove_id>` path set, the exact CDN host and manifest path and the news link prefixes. Do not add a second list of game values anywhere else.

Fields (snake_case, unknown fields are rejected):

- `id` (lowercase slug, unique), `stove_id` (the STOVE service code, unique, `[A-Z0-9_]`), `title`.
- `brand`: `publisher`, `hero` (title lines), optional `artwork` (file under `public/`, starting with `/`) and optional `tagline` with both `en` and `es`. Without them the UI shows a neutral gradient and no tagline.
- `news` (optional): STOVE `channel`, `language`, `page` (must be `https://page.onstove.com/.../` ending in `/`) and `boards`, each with `id`, a `category` (needs `news.category.<category>` in both locale catalogs) and the accepted channel `grades`. A game without `news` shows no news feed.
- `install` (optional): `folder`, `loader`, `sdk`, `boot_files` (lowercase), `cdn` host, `sdk_tested`, `process_hints` (command-line markers, matched case-insensitively), the `upf` metadata, `launch_args` and the closed enums `manifest_format`, `launch`, `anticheat` and `dependencies`. A game without `install` is news-only; install paths report `errors.install.notSupported`.
  - `loader`, `sdk` and every `boot_files` entry are paths relative to the game directory; they may sit at the root or in a subfolder (`bin/`). `WebView2Loader.dll` is looked for in the same directory as `sdk`. Do not list the SDK in `boot_files`.
  - `sdk_tested` (optional): sha256 of SDK builds confirmed by a real launch. It is informational and never blocks updating, installing or launching; an unlisted SDK only shows a notice until it connects successfully once on that computer.
  - `launch_args` (optional): arguments the `stove-loader` strategy passes to the loader, each a relative game-directory path with forward slashes (converted to backslashes for Wine), for example `["bin/ssr-stove-shield.exe"]` or `["EpicSeven.exe"]`. Every launch argument must also be listed in `boot_files`; the catalog test checks it.
  - `anticheat`: `stove-shield` or `xigncode3`.
- `experimental` (optional, top level of a game, `true`): the game is not fully supported on Linux (for example, it uses a third-party anti-cheat). The catalog test requires it for every game whose `anticheat` is not `stove-shield`. The UI shows an "Experimental" badge and asks for confirmation (naming the anti-cheat) before starting an install and before the first launch of the session; the engine refuses `launch`, `bootstrap`, `new_installation` and a fresh `prepare` unless the payload has `"accept_experimental": true` (`errors.games.experimentalNotAccepted`).

### `tools/add_game.py`

`python3 -I tools/add_game.py <community_key>/<channel_key> [--id ID] [--title T] [--board ID=category[:grades]]... [--install] [--manifest-url URL] [--engine PATH] [--folder NAME] [--dry-run]` discovers a game from public STOVE APIs and writes (or replaces, by `id`) its entry in `games/catalog.json`, then prints a checklist of what a human must still verify. It uses only the Python standard library and runs `npx prettier --write games/catalog.json` afterwards when available. `--dry-run` prints the entry instead of writing. It never writes tokens and never touches settings or the vault.

- Channel: `GET https://api.onstove.com/books/v2.0/channel/<community>/<channel>` gives `stove_id` (`community_info.game_info.game_id`), `channel` (`channel_seq`), `language` and the default title.
- Boards: the board list is `GET /books/v2.0/channel/<channel_seq>/board/basic-list` (the endpoint the page.onstove.com app uses). The first page of each board is sampled through `cwms/v3.0/article_group/BOARD/<id>/article/list`; a board is kept only when every sampled post belongs to the channel and was written by staff (`official` or `manager` `channel_grade_code`, recorded as `grades`). A board name maps to a category only when it is exactly one of a few phrases (general news, notice or announcement, maintenance or patch notes or updates, known issues, events, developer or GM notes). "Closed Events" or "Event Winners" are deliberately not mapped. If several boards map to the same category, the one already in the catalog (else the lowest id) is used. Staff boards left out are printed; add or override them with `--board ID=category[:official,manager]`. Every category needs `news.category.<category>` in both locale files, and the checklist says when one is missing (the tool does not edit locales).
- `--install` adds the `install` section from the version manifest, given by `--manifest-url` or obtained with `<engine> --live-version <STOVE_ID>` (`--engine`, default the release or debug `ember-engine`, else `src-tauri/engine/stove-engine`; its stderr, including the QR instructions, is shown). The URL must be https on `*.game.onstove.com` with the path `/game/dpms_<ID>/<ID>_<version>.json`; the manifest is capped at 8 MiB and checked with the engine's dpms-v1 rules. The loader, `launch_args`, `sdk` (the `BaseSDK.dll` record), lowercase `boot_files`, `cdn`, `process_hints`, anti-cheat (`xnina*.xem` means `xigncode3` and sets `experimental`; `ssr-stove-shield.exe` means `stove-shield`; anything else stops the tool so the enum can be extended) and `webview2` are derived from it. The SDK chunk is downloaded, its md5 verified and its sha256 is added to `sdk_tested`. `upf` is copied from the existing entry or defaults to `{"locale":"kr","type_code":1}`; `folder` comes from `--folder`, the existing entry or the title without spaces.
- Treat the output as a draft: confirm the install folder name, `upf`, dependencies, and above all test a real launch of the game before committing the SDK hash. The tool's tests are `tests/test_add_game.py` (offline, run by `tools/run_checks.py`).

Pure data, safe to copy from the STOVE page and the game's own files: ids, titles, branding, news channel and boards, folder and file names, process hints.

Needs research per game, not just data:

- `manifest_format`, `launch` and `dependencies` are enums with one variant each today (`anticheat` has two). A game that differs needs a new variant and the matching code in `manifest.rs`, `launch.rs` and `runtime.rs`, with tests.
- `sdk_tested` hashes are informational; add one only after a real launch with that SDK.
- The `cdn` host and the manifest and package layout must be confirmed from real traffic.
- To find the live version and manifest URL of a new game, run `ember-engine --live-version <STOVE_ID> [--qr <png path>]`. It needs an existing Ember installation (it reuses its protocol profile), writes a QR code to the given path (default `ember-qr.png` in `$XDG_RUNTIME_DIR` or the temp directory), waits up to five minutes for you to scan it with the STOVE app and prints one JSON line `{"game_id","live_version","manifest_url"}`. The session is throwaway: nothing is saved, no settings change and no token is printed. Failures exit non-zero with the error key on stderr.

How the engine handles several games: every catalog game with an `install` section gets its own state (installation, versions, prepared update, running process) under `games.<id>` in the `state` snapshot, while the STOVE account, the Wine root and the single heavy job slot are shared. All game-scoped RPC actions (`launch`, `stop_game`, `check_updates`, `prepare`, `apply_update`, `verify`, `uninstall`, `settings`, ...) require `payload.game_id`; the job in the snapshot carries the `game_id` it works on. A game can have its own Wine runner and environment in `settings.json` (`games.<id>.runner` and `games.<id>.env`); otherwise the general values apply.

Run `cargo test` for the engine, native protocol and shell crates, and `npm run test:ui`; the catalog validation test checks ids, hosts, paths, hashes, news URLs and locale keys.
