# Contributing

Bug reports, platform testing and focused improvements are welcome. Ember currently supports only Chaos Zero Nightmare.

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
