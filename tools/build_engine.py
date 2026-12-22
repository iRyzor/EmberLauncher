"""Build the standalone production Rust engine.

By default the engine lands in `src-tauri/engine`, where the desktop debug
builds, the tests and the Tauri shell look for it.
"""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys

root = Path(__file__).resolve().parents[1]


def build(output=None, target=None):
    command = ["cargo", "build", "--release", "--locked", "--manifest-path", "engine/rust/Cargo.toml"]
    built = root / "engine/rust/target"
    if os.environ.get("CARGO_TARGET_DIR"):
        built = root / os.environ["CARGO_TARGET_DIR"]
    if target:
        command += ["--target", target]
        built /= target
    subprocess.run(command, cwd=root, check=True)

    suffix = ".exe" if (("windows" in target) if target else sys.platform == "win32") else ""
    destination = Path(output or root / "src-tauri/engine") / ("stove-engine" + suffix)
    destination.parent.mkdir(parents=True, exist_ok=True)
    temporary = destination.with_name(destination.name + ".new")
    shutil.copy2(built / "release" / ("ember-engine" + suffix), temporary)
    os.replace(temporary, destination)
    return destination


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, help="directory that receives the engine")
    parser.add_argument("--target", help="Rust target triple, for cross builds")
    arguments = parser.parse_args()
    build(arguments.output, arguments.target)
