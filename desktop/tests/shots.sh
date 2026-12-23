#!/usr/bin/env bash
# Headless captures of the app against the fake engine (debug build only).
#   tests/shots.sh <output dir> <name> <scenario> [size] [xdotool steps...]
# A step is an xdotool command line, or `sleep N`.
set -eu
here="$(cd "$(dirname "$0")" && pwd)"
target="${CARGO_TARGET_DIR:-$here/../target}"
out="$1" name="$2" scenario="$3" size="${4:-1280x820}"
shift 4 || shift $#
mkdir -p "$out"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/run" "$work/home/Desktop" "$work/fake"
chmod 700 "$work/run"
steps="$work/steps"
: > "$steps"
for step in "$@"; do
  case "$step" in
    sleep\ *) echo "$step" >> "$steps" ;;
    *) echo "xdotool $step" >> "$steps"; echo "sleep 0.4" >> "$steps" ;;
  esac
done
cat > "$work/session" <<EOS
env -u WAYLAND_DISPLAY -u XDG_DESKTOP_PORTAL_DIR HOME="$work/home" XDG_CONFIG_HOME="$work/home/.config" \\
  XDG_RUNTIME_DIR="$work/run" DBUS_SESSION_BUS_ADDRESS=disabled: LANG="${SHOT_LANG:-es_ES.UTF-8}" LC_ALL= \\
  EMBER_DEV_ENGINE="$here/fake_engine.py" EMBER_FAKE_SCENARIO="$scenario" EMBER_FAKE_DIR="$work/fake" \\
  EMBER_FAKE_LOG="$out/$name.requests" "$target/debug/ember-launcher" ${SHOT_ARGS:-} 2> "$out/$name.log" &
app=\$!
sleep ${SHOT_WAIT:-4}
. "$steps"
sleep 0.6
import -window root "$out/$name.png"
kill \$app 2>/dev/null || true
wait \$app 2>/dev/null || true
EOS
rm -f "$out/$name.requests"
xvfb-run -a -s "-screen 0 ${size}x24" bash "$work/session"
