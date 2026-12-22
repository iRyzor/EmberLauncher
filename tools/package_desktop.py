"""Build the release desktop app and engine and package them into `release/`.

Linux: AppImage, .deb and .tar.gz. Windows: setup .exe and .zip. Run it on the
platform being packaged, or pass `--target` to cross build for Windows.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import urllib.request
import zipfile

import build_engine

root = Path(__file__).resolve().parents[1]
packaging = root / "desktop/packaging"
release = root / "release"
APP_ID = "io.ember.stove.launcher"
ICON_SIZES = ("32x32", "64x64", "128x128", "256x256", "512x512")

# Pinned AppImage tooling; downloads are verified before anything runs.
APPIMAGE_TOOLS = {
    "appimagetool": (
        "https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage",
        "ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0",
    ),
    "runtime": (
        "https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64",
        "2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d",
    ),
}
# Libraries a desktop cannot be assumed to have. libxkbcommon-x11 has to match
# its libxkbcommon, so they travel together. Everything else (C library, libxcb,
# Wayland, Vulkan and EGL drivers) is on the AppImage excludelist or host-only.
BUNDLED = {
    "libxkbcommon.so.0": "libxkbcommon0",
    "libxkbcommon-x11.so.0": "libxkbcommon-x11-0",
    "libxcb-xkb.so.1": "libxcb-xkb1",
}
# Debian packages providing what the launcher and engine link against...
LINKED = {
    "libc.so.6": "libc6", "libm.so.6": "libc6", "ld-linux-x86-64.so.2": "libc6",
    "libgcc_s.so.1": "libgcc-s1", "libxcb.so.1": "libxcb1",
    "libxkbcommon.so.0": "libxkbcommon0", "libxkbcommon-x11.so.0": "libxkbcommon-x11-0",
}
# ...and what the launcher loads with dlopen at runtime.
LOADED = ("libegl1", "libvulkan1", "libwayland-client0", "libwayland-egl1")
RECOMMENDS = ("libfreetype6:i386", "libgnutls30t64:i386 | libgnutls30:i386",
              "mesa-vulkan-drivers | vulkan-icd", "libgl1-mesa-dri", "xdg-utils")


def run(command, **kwargs):
    print("+", " ".join(str(part) for part in command), flush=True)
    return subprocess.run([str(part) for part in command], check=True, **kwargs)


def capture(command):
    return subprocess.run([str(part) for part in command], check=True, cwd=root,
                          capture_output=True, text=True, encoding="utf-8").stdout


def version():
    """desktop/Cargo.toml is the source of the version; the engine must agree."""
    found = {}
    for manifest in ("desktop/Cargo.toml", "engine/rust/Cargo.toml"):
        metadata = json.loads(capture(["cargo", "metadata", "--no-deps", "--format-version", "1",
                                       "--manifest-path", manifest]))
        found[manifest] = metadata["packages"][0]["version"]
    if len(set(found.values())) != 1:
        raise SystemExit(f"Desktop and engine versions differ: {found}")
    value = found["desktop/Cargo.toml"]
    if not re.fullmatch(r"\d+\.\d+\.\d+", value):
        raise SystemExit(f"Unsupported version for packaging: {value}")
    return value


def copy(source, destination, mode=0o644):
    destination.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(source, destination)
    destination.chmod(mode)


def normalize_modes(tree):
    for path in [tree, *tree.rglob("*")]:
        if path.is_dir() and not path.is_symlink():
            path.chmod(0o755)


def third_party_notices(triple):
    """Licence texts of every crate linked into the launcher and the engine."""
    crates = {}
    for manifest in ("desktop/Cargo.toml", "engine/rust/Cargo.toml"):
        metadata = json.loads(capture(["cargo", "metadata", "--locked", "--format-version", "1",
                                       "--filter-platform", triple, "--manifest-path", manifest]))
        packages = {package["id"]: package for package in metadata["packages"]}
        nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
        pending, seen = [metadata["resolve"]["root"]], set()
        while pending:
            current = pending.pop()
            if current in seen:
                continue
            seen.add(current)
            pending += [dep["pkg"] for dep in nodes[current]["deps"]
                        if any(kind["kind"] is None for kind in dep["dep_kinds"])]
        for identifier in seen - {metadata["resolve"]["root"]}:
            package = packages[identifier]
            if package["source"]:
                crates[(package["name"], package["version"])] = package
    summary, texts = [], {}
    for (name, number), package in sorted(crates.items()):
        summary.append(f"{name} {number}: {package['license'] or 'see licence file'}"
                       + (f"  <{package['repository']}>" if package["repository"] else ""))
        folder = Path(package["manifest_path"]).parent
        for path in sorted(folder.iterdir()):
            if path.is_file() and path.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE", "UNLICENSE")):
                text = path.read_text(encoding="utf-8", errors="replace").replace("\r\n", "\n").strip()
                texts.setdefault(text, []).append(f"{name} {number} ({path.name})")
    parts = ["Third-party Rust crates in Ember Launcher and its engine.",
             "Fonts and icons have their own files next to this one.", "", *summary]
    for text, users in texts.items():
        parts += ["", "=" * 72, *users, "=" * 72, "", text]
    return "\n".join(parts) + "\n"


def licences(folder, triple):
    folder.mkdir(parents=True)
    copy(root / "desktop/assets/fonts/LICENSE.txt", folder / "Inter-OFL.txt")
    copy(root / "desktop/assets/icons/LICENSE.txt", folder / "Lucide-ISC.txt")
    (folder / "THIRD-PARTY-LICENSES.txt").write_text(third_party_notices(triple), encoding="utf-8")
    (folder / "THIRD-PARTY-LICENSES.txt").chmod(0o644)


def build(stage, triple, cross, windows):
    """Return the launcher and a resource tree laid out as the app looks it up."""
    if "windows-msvc" in triple:
        # Self-contained executables: no Visual C++ redistributable needed.
        variable = f"CARGO_TARGET_{triple.upper().replace('-', '_')}_RUSTFLAGS"
        os.environ[variable] = (os.environ.get(variable, "") + " -C target-feature=+crt-static").strip()
    command = ["cargo", "build", "--release", "--locked", "--manifest-path", "desktop/Cargo.toml"]
    target = Path(os.environ.get("CARGO_TARGET_DIR") or "desktop/target")
    if cross:
        command += ["--target", triple]
        target /= triple
    run(command, cwd=root)
    launcher = root / target / "release" / ("ember-launcher.exe" if windows else "ember-launcher")

    resources = stage / "resources"
    engine = build_engine.build(resources / "engine", triple if cross else None)
    engine.chmod(0o755)
    for helper in ("pipe-bridge.exe", "webview-probe.exe"):
        copy(root / "engine/native" / helper, resources / "native" / helper, 0o755)
    return launcher, resources


def portable_tree(stage, launcher, resources, notices, windows):
    folder = stage / "portable/EmberLauncher"
    copy(launcher, folder / ("EmberLauncher.exe" if windows else "ember-launcher"), 0o755)
    shutil.copytree(resources, folder, dirs_exist_ok=True)
    shutil.copytree(notices, folder / "licenses")
    # Explicit allowlist: nothing else from the source tree is published.
    for name in ("README.md", "CONTRIBUTING.md", "SECURITY.md", "public/ember.svg",
                 "docs/COMPATIBILITY.md", "docs/PRIVACY.md", "docs/BUILDING.md",
                 "docs/screenshots/game.png", "docs/screenshots/library.png"):
        copy(root / name, folder / name)
    normalize_modes(folder)
    return folder


def archive(folder, value, windows):
    files = sorted(path for path in folder.rglob("*") if path.is_file())
    if windows:
        output = release / f"EmberLauncher-{value}-windows-x64.zip"
        with zipfile.ZipFile(output, "w", zipfile.ZIP_DEFLATED) as bundle:
            for path in files:
                bundle.write(path, "EmberLauncher/" + path.relative_to(folder).as_posix())
    else:
        def anonymous(entry):
            entry.uid = entry.gid = 0
            entry.uname = entry.gname = "root"
            return entry

        output = release / f"EmberLauncher-{value}-linux-x86_64.tar.gz"
        with tarfile.open(output, "w:gz") as bundle:
            for path in files:
                bundle.add(path, "EmberLauncher/" + path.relative_to(folder).as_posix(), filter=anonymous)
    return output


def linux_tree(tree, launcher, resources, notices):
    """The /usr layout shared by the .deb and the AppImage."""
    copy(launcher, tree / "usr/bin/ember-launcher", 0o755)
    library = tree / "usr/lib/ember-launcher"
    shutil.copytree(resources, library)
    run(["strip", "--strip-unneeded", library / "engine/stove-engine"])
    copy(packaging / f"{APP_ID}.desktop", tree / f"usr/share/applications/{APP_ID}.desktop")
    for size in ICON_SIZES:
        copy(packaging / f"icons/{size}.png", tree / f"usr/share/icons/hicolor/{size}/apps/ember-launcher.png")
    documents = tree / "usr/share/doc/ember-launcher"
    shutil.copytree(notices, documents)
    (documents / "copyright").write_text(
        "Ember Launcher, https://github.com/iRyzor/EmberLauncher\n"
        "Licences of third-party components are in the other files of this directory.\n")
    (documents / "copyright").chmod(0o644)


def dynamic(binary):
    """NEEDED libraries and the newest glibc symbol version an ELF file asks for."""
    needed = re.findall(r"\(NEEDED\).*\[(.+)\]", capture(["readelf", "-d", binary]))
    glibc = [tuple(map(int, item.split("."))) for item in
             re.findall(r"GLIBC_(\d+(?:\.\d+)+)", capture(["readelf", "-V", binary]))]
    return needed, max(glibc, default=(2, 17))


def debian(stage, value, launcher, resources, notices):
    tree = stage / "deb"
    linux_tree(tree, launcher, resources, notices)
    needed, glibc = set(), (2, 17)
    for binary in (launcher, resources / "engine/stove-engine"):
        libraries, newest = dynamic(binary)
        needed.update(libraries)
        glibc = max(glibc, newest)
    unknown = needed - LINKED.keys()
    if unknown:
        raise SystemExit(f"Add the Debian package of these libraries to LINKED: {sorted(unknown)}")
    packages = {LINKED[name] for name in needed} - {"libc6"}
    depends = [f"libc6 (>= {'.'.join(map(str, glibc))})", *sorted(packages | set(LOADED))]
    files = sorted(path for path in tree.rglob("*") if path.is_file())
    size = sum(-(-path.stat().st_size // 1024) for path in files)
    control = tree / "DEBIAN"
    control.mkdir()
    (control / "control").write_text(
        f"Package: ember-launcher\nVersion: {value}\nArchitecture: amd64\n"
        f"Installed-Size: {size}\nMaintainer: ember\nSection: games\nPriority: optional\n"
        f"Depends: {', '.join(depends)}\nRecommends: {', '.join(RECOMMENDS)}\n"
        "Description: Independent launcher for STOVE games\n"
        " Native desktop launcher for STOVE games, run through Wine or Proton.\n")
    (control / "md5sums").write_text("".join(
        f"{hashlib.md5(path.read_bytes()).hexdigest()}  {path.relative_to(tree).as_posix()}\n" for path in files))
    for name in ("control", "md5sums"):
        (control / name).chmod(0o644)
    copy(packaging / "postinst.sh", control / "postinst", 0o755)
    normalize_modes(tree)
    output = release / f"EmberLauncher-{value}-linux-amd64.deb"
    run(["dpkg-deb", "--root-owner-group", "-Zxz", "--build", tree, output])
    return output


def fetch(name):
    """Download a pinned tool into its own directory and verify it every time."""
    url, digest = APPIMAGE_TOOLS[name]
    destination = release / ".tools" / digest / name
    if not destination.is_file():
        destination.parent.mkdir(parents=True, exist_ok=True)
        temporary = destination.with_name(name + ".part")
        with urllib.request.urlopen(url, timeout=120) as response, open(temporary, "wb") as output:
            shutil.copyfileobj(response, output)
        os.replace(temporary, destination)
    if hashlib.sha256(destination.read_bytes()).hexdigest() != digest:
        destination.unlink()
        raise SystemExit(f"Checksum mismatch for {name} from {url}")
    destination.chmod(0o755)
    return destination


def system_library(name):
    for line in capture(["ldconfig", "-p"]).splitlines():
        if line.strip().startswith(name + " ") and "x86-64" in line:
            return Path(line.split("=>")[1].strip()).resolve(strict=True)
    raise SystemExit(f"Install {BUNDLED[name]} to build the AppImage: {name} not found")


def appimage(stage, value, launcher, resources, notices):
    tree = stage / "EmberLauncher.AppDir"
    linux_tree(tree, launcher, resources, notices)
    library = tree / "usr/lib/ember-launcher/lib"
    for name, package in BUNDLED.items():
        copy(system_library(name), library / name, 0o644)
        run(["patchelf", "--set-rpath", "$ORIGIN", library / name])
        notice = Path("/usr/share/doc") / package / "copyright"
        if not notice.is_file():
            raise SystemExit(f"Missing licence of bundled library: {notice}")
        copy(notice, tree / f"usr/share/doc/{package}/copyright")
    # RUNPATH on the executable, never LD_LIBRARY_PATH: Wine, xdg-open and the
    # browser inherit the environment.
    run(["patchelf", "--set-rpath", "$ORIGIN/../lib/ember-launcher/lib", tree / "usr/bin/ember-launcher"])
    (tree / "AppRun").symlink_to("usr/bin/ember-launcher")
    copy(packaging / f"{APP_ID}.desktop", tree / f"{APP_ID}.desktop")
    copy(packaging / "icons/256x256.png", tree / "ember-launcher.png")
    (tree / ".DirIcon").symlink_to("ember-launcher.png")
    normalize_modes(tree)

    tool, runtime = fetch("appimagetool"), fetch("runtime")
    output = release / f"EmberLauncher-{value}-linux-x86_64.AppImage"
    with tempfile.TemporaryDirectory(prefix="ember-appimagetool-") as work:
        run([tool, "--no-appstream", "--runtime-file", runtime, tree, output], cwd=work,
            env=dict(os.environ, ARCH="x86_64", APPIMAGE_EXTRACT_AND_RUN="1"))
    output.chmod(0o755)
    return output


def find_makensis():
    found = shutil.which("makensis")
    for variable in ("ProgramFiles(x86)", "ProgramFiles"):
        candidate = Path(os.environ.get(variable, "")) / "NSIS/makensis.exe"
        if not found and os.environ.get(variable) and candidate.is_file():
            found = str(candidate)
    if not found:
        raise SystemExit("makensis (NSIS 3) is required for the Windows installer")
    return found


def installer(stage, value, launcher, resources, notices):
    contents = stage / "installer"
    copy(launcher, contents / "ember-launcher.exe")
    shutil.copytree(resources, contents, dirs_exist_ok=True)
    shutil.copytree(notices, contents / "licenses")
    files = sorted(path for path in contents.rglob("*") if path.is_file())
    folders = sorted({path.parent.relative_to(contents) for path in files} - {Path(".")}, reverse=True)

    def inside(path):
        return "\\".join(("$INSTDIR", *path.parts))

    install, uninstall = [], []
    for path in files:
        relative = path.relative_to(contents)
        install += [f'SetOutPath "{inside(relative.parent)}"', f'File "{path}"']
        uninstall.append(f'Delete "{inside(relative)}"')
    uninstall += [f'RMDir "{inside(folder)}"' for folder in folders]
    (stage / "files.nsh").write_text(
        "!macro EmberInstallFiles\n" + "\n".join(install) + "\n!macroend\n"
        "!macro EmberUninstallFiles\n" + "\n".join(uninstall) + "\n!macroend\n", encoding="utf-8-sig")
    size = sum(path.stat().st_size for path in files) // 1024
    output = release / f"EmberLauncher-{value}-windows-x64-setup.exe"
    option = "/" if sys.platform == "win32" else "-"
    definitions = {"VERSION": value, "FILES": stage / "files.nsh", "OUTFILE": output,
                   "ICON": packaging / "icon.ico", "ESTIMATEDSIZE": size}
    run([find_makensis(), f"{option}V2",
         *(f"{option}D{name}={data}" for name, data in definitions.items()), packaging / "installer.nsi"])
    return output


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", help="Windows target triple to cross build from another system")
    arguments = parser.parse_args()
    host = re.search(r"^host: (\S+)$", capture(["rustc", "-vV"]), re.MULTILINE).group(1)
    triple = arguments.target or host
    windows = "windows" in triple
    if not windows and (triple != host or "x86_64" not in triple or "linux" not in triple):
        raise SystemExit("Packages are produced for x86_64 Linux and Windows")
    value = version()
    release.mkdir(exist_ok=True)
    stage = release / ".package"
    shutil.rmtree(stage, ignore_errors=True)
    stage.mkdir()

    launcher, resources = build(stage, triple, bool(arguments.target), windows)
    notices = stage / "licenses"
    licences(notices, triple)
    outputs = [archive(portable_tree(stage, launcher, resources, notices, windows), value, windows)]
    if windows:
        outputs.append(installer(stage, value, launcher, resources, notices))
    else:
        outputs.append(debian(stage, value, launcher, resources, notices))
        outputs.append(appimage(stage, value, launcher, resources, notices))
    shutil.rmtree(stage)
    for output in outputs:
        print(f"{output.stat().st_size:>12}  {output.relative_to(root)}")


if __name__ == "__main__":
    main()
