<div align="center">
  <img src="assets/ember.svg" width="64" alt="Ember logo" />
  <h1>Ember Launcher</h1>
  <p>A standalone alternative STOVE launcher for Linux and Windows.</p>
  <p>Currently supports <strong>Chaos Zero Nightmare</strong>; Epic Seven is experimental (installs and launches in our tests, but uses the XIGNCODE3 anti-cheat).</p>
  <p><a href="https://github.com/iRyzor/EmberLauncher/releases">Download the beta</a> · <a href="docs/BUILDING.md">Build from source</a> · <a href="https://github.com/iRyzor/EmberLauncher/issues">Report an issue</a></p>
</div>

![Chaos Zero Nightmare in Ember](docs/screenshots/game.png)

<sub>Screenshots show the current development interface with sample play data. Release 0.10.5 and earlier look different.</sub>

## What you can do

- **Play without the official launcher.** Start Chaos Zero Nightmare and close your running game directly from Ember.
- **Sign in with QR.** Approve access in the official STOVE mobile app. Ember never asks for your password.
- **Keep your session.** Optional “Remember me” uses your operating system's credential store.
- **Update and play in one click.** Ember downloads, verifies and applies the update, then opens the game. If an update fails you can still play the installed version.
- **Manage your installation.** Install the game, verify and repair files, resume downloads, choose a Wine or Proton build per game, or move an installation to the trash.
- **Keep track.** See your play time and a history of sessions, updates and checks, stored only on your computer.
- **Find anything.** Press `Ctrl+K` to search games, actions and news.
- **Read official news.** Browse STOVE announcements with unread markers and an in-app reader.
- **Choose your language.** English and Spanish are available. News posts retain their original language.

## Get started

1. Download a package from [Releases](https://github.com/iRyzor/EmberLauncher/releases).
2. Open Ember and select your existing installation, or use the setup guide to create a new one.
3. Scan the QR code with the STOVE mobile app and approve the sign-in.
4. Install any required game files, then press **Play now**.

Ember downloads the official startup files. The game downloads its additional content on first launch.

### Packages and requirements

| Platform | Packages | Status |
| --- | --- | --- |
| Linux x86_64 | AppImage, `.deb`, portable `.tar.gz` | Tested with Wine on Linux |
| Windows x64 | Setup `.exe`, portable `.zip` | Experimental; testing on Windows hardware is pending |
| macOS | No current package | Experimental source support |

Linux CI packages target **Ubuntu 22.04 (glibc 2.35 or newer)** and require Wine, a graphics driver with Vulkan or OpenGL, and an X11 or Wayland desktop. GTK and WebKitGTK are no longer needed. CI checks AppImage startup on Ubuntu 22.04 and Debian 12; see each release's notes for completed checks. An AppImage does not remove the glibc requirement. The older, locally built **v0.10.0** packages require glibc 2.44 or newer.

On Windows the games need **Microsoft Edge WebView2 Runtime**; Ember itself does not. The setup installer can download it when needed. Portable packages must be extracted in full; keep the executable, engine and native helpers together. Current Windows builds are unsigned.

You do not need Rust or Python to run a downloaded package. See [compatibility](docs/COMPATIBILITY.md) for the current limits.

## A library built around your game

![Ember game library](docs/screenshots/library.png)

A focused library, installation controls and official announcements in one place. Chaos Zero Nightmare is the only game with tested install and launch support. Epic Seven is experimental: it installs and launches in our tests on Linux, but it uses the XIGNCODE3 anti-cheat, which could stop working or flag accounts at any time, so Ember asks for confirmation first. Support for other titles is not implied.

## Your account stays on your device

Your password is never collected. Session tokens remain in Ember's private engine and are not sent to the interface. Without “Remember me”, they are discarded when Ember closes. With it enabled, the refresh credential is stored in the system credential manager.

“Remember me” is optional and off by default. Its real restore flow in Ember still needs broader validation. Read the [privacy notes](docs/PRIVACY.md) for storage, deletion and reporting guidance.

## Development

Built with **Rust** and [GPUI](https://www.gpui.rs/) through [GPUI Kit](https://github.com/longbridge/gpui-kit). See [Building](docs/BUILDING.md) for prerequisites and commands, and [Contributing](CONTRIBUTING.md) for useful bug reports and changes.

Developed by [Ryzor](https://github.com/iRyzor).

---

Ember is an independent community project, not affiliated with or endorsed by STOVE, Smilegate or Super Creative. Game artwork, news content and trademarks belong to their respective owners. Service changes may affect compatibility; Ember cannot guarantee that STOVE permits alternative clients. A legitimate STOVE account and access to the game are required.
