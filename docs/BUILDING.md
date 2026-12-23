# Building Ember

## Prerequisites

- A current stable Rust toolchain.
- Linux: `pkg-config`, `libfontconfig-dev`, `libxcb1-dev`, `libxkbcommon-dev` and `libxkbcommon-x11-dev` (or your distribution's equivalents).
- Windows: the Visual Studio C++ build tools and a Windows SDK.
- Python 3 and `uv` for development tools and test oracles; they are not included in the shipped application.
- Wine on Linux for running the game. Building the interface does not require a STOVE account or a game installation.

The repository includes the native helper executables and their C sources. Changes to those helpers require an appropriate Windows cross compiler.

## Build and run

The app is in `desktop/`, the engine it drives in `engine/rust/`.

```sh
python tools/build_engine.py
cargo run --locked --manifest-path desktop/Cargo.toml
```

`build_engine.py` puts the engine in `engine/bin/`, where debug builds of the app and the tests look for it.

## Checks

```sh
cargo fmt --manifest-path desktop/Cargo.toml --check
cargo clippy --locked --all-targets --manifest-path desktop/Cargo.toml -- -D warnings
cargo test --locked --manifest-path desktop/Cargo.toml
cargo test --locked --manifest-path engine/native-protocol/Cargo.toml
cargo test --locked --manifest-path engine/rust/Cargo.toml -- --test-threads=1
uv sync --project tests/oracles --python 3.11 --locked
uv run --project tests/oracles python tools/build_oracles.py
uv run --project tests/oracles python tools/run_checks.py
```

The optional credential-store diagnostic is ignored by default. It uses a separate synthetic entry, never an account credential:

```sh
cargo test --locked --manifest-path engine/rust/Cargo.toml --test credential_store -- --ignored
```

## Package

```sh
python tools/package_desktop.py
```

The version comes from `desktop/Cargo.toml`; the engine's must match. Results are written to `release/`: an AppImage, a `.deb` and a `.tar.gz` on Linux, a setup `.exe` and a `.zip` on Windows.

- Linux also needs `patchelf`, `file`, `readelf`, `strip`, `ldconfig` and `dpkg-deb`. The AppImage tool and runtime are downloaded at pinned versions and verified by SHA-256. Build on the oldest distribution you support (releases use Ubuntu 22.04) so the glibc requirement stays low.
- Windows also needs [NSIS 3](https://nsis.sourceforge.io/).

Cross building the Windows packages with `--target` is experimental: release builds of the UI toolkit compile shaders with `fxc.exe`, so they need Windows or a `GPUI_SHADERS_DIR` with precompiled shaders. It does not replace a real Windows desktop and game test.

To check an AppImage, including that its window opens and closes cleanly:

```sh
xvfb-run -a python3 tools/check_appimage.py release/EmberLauncher-<version>-linux-x86_64.AppImage --desktop
```

## Automation

`.github/workflows/build.yml` checks Linux and Windows on pull requests, and macOS as source only on other runs. It packages Linux and Windows for main, tags, manual runs and pull requests labelled `package`, and starts the AppImage on Ubuntu 22.04 and Debian 12. Published-release notes must describe the checks that actually ran, rather than assuming the full platform matrix passed.

## Wine network recovery check

On Linux with Wine and the MinGW x86_64 compiler installed, run:

```sh
python tools/check_wine_network.py
```

This opt-in check replays Win32 API failures against the production bridge code in a disposable Wine prefix. It verifies recovery before pipe creation, handling of transient service locks, refusal to proceed when recovery fails, and that native Windows startup skips Wine recovery. API responses are simulated; no services are stopped or reconfigured, and this does not replace a real game test. It never uses an existing prefix, account or game installation.

To rebuild the shipped bridge after changing its C source:

```sh
x86_64-w64-mingw32-gcc -std=c11 -O2 -Wall -Wextra -Werror -municode -static -s -Wl,--no-insert-timestamp engine/native/pipe_bridge.c -o engine/native/pipe-bridge.exe -liphlpapi -ladvapi32
```
