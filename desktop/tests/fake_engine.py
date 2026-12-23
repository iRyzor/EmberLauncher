#!/usr/bin/env python3
"""Stand-in for stove-engine used to drive the desktop app without any account,
game or network. All data is invented.

    EMBER_DEV_ENGINE=desktop/tests/fake_engine.py EMBER_FAKE_SCENARIO=update cargo run

Debug builds only. EMBER_FAKE_DIR holds generated images and, optionally,
EMBER_FAKE_LOG records every request.
"""

import base64
import json
import os
import struct
import sys
import tempfile
import time
import zlib

SCENARIO = os.environ.get("EMBER_FAKE_SCENARIO", "ready")
FOLDER = os.environ.get("EMBER_FAKE_DIR") or tempfile.mkdtemp(prefix="ember-fake-")
LOG = os.environ.get("EMBER_FAKE_LOG")
CZN, E7 = "chaos-zero-nightmare", "epic-seven"
NOW = int(time.time() * 1000)
HOUR = 3600 * 1000
DAY = 24 * HOUR
IMAGES = "https://d2x8kymwjom7h7.cloudfront.net/fake/"
RUNNERS = [
    {"name": "GE-Proton9-20", "path": "/opt/runners/GE-Proton9-20/proton", "kind": "proton"},
    {"name": "wine-10.0", "path": "/usr/bin/wine", "kind": "wine"},
]


def png(width, height, pixel):
    rows = b"".join(
        b"\x00" + b"".join(bytes(pixel(x, y)) for x in range(width))
        for y in range(height)
    )

    def chunk(kind, data):
        body = kind + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body))

    header = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", header)
        + chunk(b"IDAT", zlib.compress(rows))
        + chunk(b"IEND", b"")
    )


def qr_png():
    def finder(x, y, a, b):
        u, v = x - a, y - b
        if 0 <= u < 7 and 0 <= v < 7:
            return u in (0, 6) or v in (0, 6) or (2 <= u < 5 and 2 <= v < 5)
        return None

    def pixel(px, py):
        x, y = px // 8, py // 8
        on = None
        for a, b in ((0, 0), (14, 0), (0, 14)):
            if on is None:
                on = finder(x, y, a, b)
        if on is None:
            on = (x * 7 + y * 13 + x * y * 3) % 5 < 2
        return (32, 36, 26) if on else (244, 245, 241)

    return base64.b64encode(png(168, 168, pixel)).decode()


def banner(index):
    base = [(120, 70, 140), (50, 110, 130), (150, 90, 60), (70, 120, 80)][index % 4]

    def pixel(x, y):
        stripe = 40 if (x + y * 2) // 40 % 2 else 0
        return tuple(min(255, c + stripe + y // 4) for c in base)

    path = os.path.join(FOLDER, f"banner{index}.png")
    if not os.path.exists(path):
        with open(path, "wb") as handle:
            handle.write(png(360, 180, pixel))
    return path


def game(**extra):
    state = {
        "version": 58,
        "sdk": {"version": "1.0", "tested": True},
        "updates": {"published_version": 58, "update_available": False},
        "prepared": False,
        "resumable_download": None,
        "recovery_needed": False,
        "prepared_summary": None,
        "game_directory": "/games/library/Smilegate/Games/ChaosZeroNightmare",
        "game_installed": True,
        "fresh_destination": False,
        "game_running": False,
        "game_starting": False,
        "launch_phase": None,
        "stop": None,
        "runner": RUNNERS[0]["path"],
        "env": "",
        "runner_override": None,
        "env_override": None,
        "auto_update": False,
        "playtime": {
            "total_seconds": 42 * 3600 + 18 * 60,
            "week_seconds": 5 * 3600 + 40 * 60,
            "last_played_at": NOW - HOUR,
            "session_seconds": None,
        },
    }
    state.update(extra)
    return state


def missing(**extra):
    state = dict(
        version=None,
        sdk=None,
        updates=None,
        game_installed=False,
        game_directory=None,
        playtime={"total_seconds": 0, "week_seconds": 0, "last_played_at": None, "session_seconds": None},
    )
    state.update(extra)
    return game(**state)


state = {
    "remember_session": True,
    "account_warning": None,
    "system_language": "en",
    "phase": "ready",
    "detail": None,
    "image": None,
    "connected": True,
    "reauth_required": False,
    "job": None,
    "root": "/games/library/Smilegate",
    "suggested_prefix": "/home/player/.local/share/ember/prefix",
    "platform": "linux",
    "native_game": False,
    "runtime_prefix": "/games/library",
    "runner": RUNNERS[0]["path"],
    "runners": RUNNERS,
    "env": "",
    "games": {
        CZN: game(),
        E7: game(
            version=54,
            updates={"published_version": 54, "update_available": False},
            game_directory="/games/library/Smilegate/Games/EpicSeven",
            playtime={"total_seconds": 6 * 3600 + 5 * 60, "week_seconds": 0, "last_played_at": NOW - 3 * DAY, "session_seconds": None},
        ),
    },
    "preferences": {
        "check_on_start": True,
        "notifications": True,
        "minimize_on_play": False,
        "language": os.environ.get("EMBER_FAKE_LANGUAGE", "system"),
    },
    "activity": [
        {"id": 4, "game_id": CZN, "kind": "played", "at": NOW - HOUR, "params": {"seconds": 4320}},
        {"id": 3, "game_id": E7, "kind": "verified", "at": NOW - DAY, "params": {"matching": 812, "files": 812}},
        {"id": 2, "game_id": E7, "kind": "installed", "at": NOW - 19 * DAY, "params": {"version": 54}},
        {"id": 1, "game_id": CZN, "kind": "updated", "at": NOW - 20 * DAY, "params": {"from": 57, "to": 58}},
    ],
}

polls = 0
login_polls = None
read = {CZN: {3, 4}, E7: {13}}


def progress(done, total=1280 * 1024 * 1024):
    return {
        "phase": "download",
        "downloaded_bytes": int(total * done),
        "total_bytes": total,
        "bytes_per_second": 24 * 1024 * 1024,
        "eta_seconds": total * (1 - done) / (24 * 1024 * 1024),
        "package_index": 3,
        "package_count": 9,
        "path": "bin/data/packages/chapter_07.pak",
    }


def job(kind, game_id, **extra):
    value = {"kind": kind, "game_id": game_id, "running": True, "error": None, "result": None}
    value.update(extra)
    return value


def set_update(game_id):
    state["games"][game_id].update(
        version=54 if game_id == E7 else 57,
        updates={"published_version": 55 if game_id == E7 else 58, "update_available": True},
    )


def signed_out():
    state.update(connected=False, phase="signed_out", remember_session=False)


games = state["games"]
if SCENARIO in ("signedout", "qr_pending", "qr_expired", "qr_connect"):
    signed_out()
elif SCENARIO in ("notinstalled", "setup", "setup_runners"):
    games[CZN] = missing()
    state.update(runtime_prefix=None, activity=[])
    signed_out()
elif SCENARIO == "install_ready":
    games[CZN] = missing(fresh_destination=True, game_directory="/games/new/Smilegate/Games/ChaosZeroNightmare")
elif SCENARIO == "installing":
    games[CZN] = missing(fresh_destination=True, game_directory="/games/new/Smilegate/Games/ChaosZeroNightmare")
    state["job"] = job("update", CZN, step="download", launch=False, repair=False, progress=progress(0.42))
elif SCENARIO == "update":
    set_update(E7)
elif SCENARIO == "downloading":
    set_update(E7)
    state["job"] = job("update", E7, step="download", launch=True, repair=False, progress=progress(0.31))
elif SCENARIO in ("running", "force"):
    games[CZN].update(game_running=True)
    games[CZN]["playtime"]["session_seconds"] = 2537
    if SCENARIO == "force":
        games[CZN]["stop"] = {"kind": "stop_game", "running": False, "error": None, "result": {"closed": False, "force_required": True}}
elif SCENARIO == "closing":
    games[CZN].update(game_running=True, stop={"kind": "stop_game", "running": True, "error": None, "result": None})
elif SCENARIO == "error":
    state["job"] = job("verify", CZN, running=False, error={"key": "errors.fs.installationInUse", "params": {}})
elif SCENARIO == "terms":
    set_update(E7)
    state["job"] = job(
        "update", E7, running=False, launch=True, repair=False,
        error={"key": "errors.stove.termsRequired", "params": {"game_id": E7}},
    )
elif SCENARIO == "reauth":
    signed_out()
    state.update(reauth_required=True, phase="session_expired")
elif SCENARIO == "restoring":
    state.update(connected=False, remember_session=True, job=job("restore_account", None))
elif SCENARIO == "failed_update":
    set_update(CZN)
elif SCENARIO == "queued":
    # Another game's download holds the session for a while.
    set_update(E7)
    state["job"] = job("prepare", E7, progress=progress(0.2), _rate=0.05)
elif SCENARIO == "restore_fails":
    signed_out()
    state["remember_session"] = True
elif SCENARIO == "broken":
    # The executable is gone; the installation is still known.
    games[CZN].update(game_installed=False, repairable=True)
elif SCENARIO == "automatic":
    set_update(CZN)
    state["job"] = job("prepare", CZN, automatic=True, progress=progress(0.37))
elif SCENARIO == "bootstrap":
    games[CZN] = missing()
    state.update(runtime_prefix=None, activity=[])
elif SCENARIO == "applying":
    set_update(CZN)
    full = progress(1)
    full.update(bytes_per_second=0, eta_seconds=None)
    state["job"] = job("update", CZN, step="apply", launch=True, repair=False, progress=full)
elif SCENARIO == "starting":
    games[CZN].update(game_starting=True, launch_phase="launch_waiting_sdk")
elif SCENARIO == "running_signed_out":
    signed_out()
    games[CZN].update(game_running=True)
elif SCENARIO == "uninstall_error":
    signed_out()
elif SCENARIO == "pending":
    set_update(E7)
    games[E7].update(
        prepared=True,
        prepared_summary={
            "installed_version": 54, "published_version": 55, "change_count": 3, "download_bytes": 1280,
            "changes": [
                {"path": "bin/data/packages/chapter_07.pak", "action": "create"},
                {"path": "bin/EpicSeven.exe", "action": "replace"},
                {"path": "bin/data/packages/old.pak", "action": "delete"},
            ],
        },
    )
    games[CZN].update(recovery_needed=True, sdk={"version": "2.0", "tested": False})


if SCENARIO in ("many_runners", "setup_runners"):
    RUNNERS += [{"name": f"GE-Proton{n}-1", "path": f"/opt/runners/GE-Proton{n}-1/proton", "kind": "proton"} for n in range(10, 22)]


def item(game_id, ident, category, title, days):
    page = "chaoszeronightmare/en" if game_id == CZN else "epicseven/global"
    return {
        "id": ident,
        "title": title,
        "summary": "Invented text used to exercise the layout.",
        "category": category,
        "published_at": NOW - days * DAY,
        "updated_at": 0,
        "image": f"{IMAGES}{ident % 4}.png",
        "url": f"https://page.onstove.com/{page}/view/{ident}",
        "read": ident in read[game_id],
    }


def feed(game_id):
    if game_id == CZN:
        rows = [
            (1, "announcements", "Scheduled maintenance for the season changeover", 0),
            (2, "updates", "Patch notes: new chapter and balance adjustments across every faction", 11),
            (3, "teamNotes", "A note from the team about the next event", 15),
            (4, "incidents", "Known issues after the latest maintenance", 19),
            (5, "updates", "Client update notice", 25),
            (6, "announcements", "Community rewards distribution", 30),
        ]
    else:
        rows = [
            (11, "updates", "Patch information", 0),
            (12, "events", "Weekend event with double rewards", 2),
            (13, "announcements", "Restricted accounts report", 4),
        ]
    if SCENARIO == "many_news":
        rows = [(i + 100 * n, c, t, d + 30 * n) for n in range(5) for i, c, t, d in rows]
    return [item(game_id, i, c, t, d) for i, c, t, d in rows]


ARTICLE = f"""<div style="color:red"><h2>Maintenance schedule</h2>
<p>The servers will be unavailable while the new season is installed. <strong>Thank you</strong> for your patience.</p>
<ul><li>Start: 09:00 UTC</li><li>Expected end: 13:00 UTC</li></ul>
<p><img src="{IMAGES}2.png" alt="banner"></p>
<table><tr><th>Reward</th><th>Amount</th></tr><tr><td>Crystals</td><td>300</td></tr></table>
<p>See the <a href="https://page.onstove.com/chaoszeronightmare/en/view/2">patch notes</a> for details.</p>
<script>alert(1)</script></div>"""


def news(payload):
    game_id = payload.get("game_id")
    if payload.get("article_id"):
        found = [i for i in feed(game_id) if i["id"] == payload["article_id"]]
        article = dict(found[0], content=ARTICLE) if found else None
        return {"news": {"article": article, "fetched_at": NOW}, "loading": False, "cached": False, "error": None}
    items = feed(game_id)
    return {
        "news": {"game_id": game_id, "items": items, "partial": False, "fetched_at": NOW},
        "loading": False,
        "cached": False,
        "unread": sum(not i["read"] for i in items),
        "error": None,
    }


def news_images(payload):
    images = {}
    for url in payload.get("urls", [])[:20]:
        name = url.rsplit("/", 1)[-1].split(".")[0]
        images[url] = {"path": banner(int(name) if name.isdigit() else 0), "loading": False, "error": None}
    return {"images": images}


def advance():
    """One poll worth of simulated time."""
    global login_polls
    if login_polls is not None and state["image"]:
        login_polls += 1
        if SCENARIO in ("qr_connect", "setup") and login_polls >= 3:
            state.update(image=None, connected=True, phase="ready")
    current = state["job"]
    static = ("installing", "downloading", "restoring", "automatic", "applying")
    if not current or not current["running"] or SCENARIO in static:
        return
    game_id = current["game_id"]
    if current["kind"] == "restore_account":
        current["_done"] = current.get("_done", 0) + 1
        if current["_done"] >= 2:
            current.update(running=False, error={"key": "errors.session.savedInvalid", "params": {}})
        return
    if current["kind"] in ("update", "prepare"):
        done = current.get("_done", 0) + current.get("_rate", 0.25)
        current["_done"] = done
        current["progress"] = progress(min(done, 1))
        if done < 1:
            return
        if SCENARIO == "failed_update":
            current.update(running=False, error={"key": "errors.download.interrupted", "params": {}})
            return
        current.update(running=False, result={"updated": True, "repaired_files": 0, "launched": current.get("launch", False)})
        target = games[game_id]
        version = (target["updates"] or {}).get("published_version") or 58
        target.update(
            version=version, game_installed=True, fresh_destination=False,
            updates={"published_version": version, "update_available": False},
        )
        if current.get("launch"):
            target["game_running"] = True
        return
    current.update(running=False)
    if current["kind"] == "uninstall" and SCENARIO == "uninstall_error":
        current["error"] = {"key": "errors.uninstall.trashFailedReview", "params": {}}
        return
    if current["kind"] == "check_updates" and SCENARIO == "check_fails" and game_id == E7:
        current["error"] = {"key": "errors.stove.network", "params": {}}
        return
    if current["kind"] == "check_updates":
        current["result"] = games[game_id]["updates"] or {}
    elif current["kind"] == "bootstrap":
        current["result"] = {"prefix_created": True}
        state["runtime_prefix"] = state.get("_prefix")
        games[CZN] = missing(fresh_destination=True, game_directory=state["_prefix"] + "/drive_c/Smilegate/Games/ChaosZeroNightmare")
    elif current["kind"] == "apply_update":
        games[game_id].update(prepared=False, prepared_summary=None, version=55, updates={"published_version": 55, "update_available": False})
        current["result"] = {"updated": True}
    elif current["kind"] == "recover_update":
        games[game_id]["recovery_needed"] = False
        current["result"] = {}
    elif current["kind"] == "verify":
        current["result"] = {"matching": 812, "files": 812}
    else:
        current["result"] = {"runtime_ready": True, "runtime_version": "126.0.2592.87", "uninstalled": True}


def act(action, payload):
    global login_polls, polls
    game_id = payload.get("game_id")
    if action == "news":
        return news(payload)
    if action == "news_images":
        return news_images(payload)
    if action == "news_read":
        ids = payload.get("ids") or [i["id"] for i in feed(game_id)]
        read[game_id].update(ids)
        return {"ok": True}
    error = None
    if action == "poll":
        polls += 1
        advance()
    elif action == "login":
        state.update(image=qr_png(), phase="qr_pending", connected=False)
        login_polls = 0
        if SCENARIO == "qr_expired":
            state.update(image=None, phase="qr_expired")
    elif action == "open_folder" and SCENARIO == "sheet_error":
        error = {"key": "errors.install.openFolderFailed", "params": {}}
    elif action == "restore_session" and SCENARIO == "restore_fails":
        state["job"] = job("restore_account", None)
    elif action == "renew_session":
        state["job"] = job(action, None)
    elif action == "logout":
        signed_out()
    elif action == "account_settings":
        state["remember_session"] = payload.get("remember_session", False)
    elif action == "preferences":
        state["preferences"].update(payload)
    elif action == "launch":
        if SCENARIO == "launch_error":
            error = {"key": "errors.runtime.webview2NotDetected", "params": {}}
        else:
            games[game_id]["game_running"] = True
            games[game_id]["playtime"]["session_seconds"] = 1
    elif action in ("stop_game", "force_stop_game"):
        games[game_id].update(game_running=False, stop=None)
    elif action in ("update", "prepare"):
        state["job"] = job(action, game_id, step="download", launch=payload.get("launch", False), repair=payload.get("repair", False), progress=progress(0.02))
    elif action == "cancel_download":
        state["job"].update(running=False, result={"cancelled": True})
    elif action == "bootstrap":
        state["_prefix"] = payload["prefix"]
        state["job"] = job("bootstrap", None, detail="runtime.installingWebview2")
    elif action in ("check_updates", "verify", "prepare_dependencies", "uninstall", "apply_update", "recover_update"):
        state["job"] = job(action, game_id)
    elif action == "settings":
        overrides = payload.get("overrides")
        if overrides is None:
            state.update(root=payload["root"], runner=payload["runner"], env=payload.get("env", ""))
        else:
            target = games[game_id]
            if "auto_update" in overrides:
                target["auto_update"] = overrides["auto_update"]
            if "runner" in overrides:
                target["runner_override"] = overrides["runner"]
                target["runner"] = overrides["runner"] or state["runner"]
            if "env" in overrides:
                target["env_override"] = overrides["env"]
    elif action not in ("state", "restore_session", "open_folder", "new_installation"):
        error = {"key": "errors.engine.operationUnavailable", "params": {}}
    snapshot = {k: v for k, v in state.items() if not k.startswith("_")}
    if error:
        snapshot = dict(snapshot, error=error)
    return snapshot


def main():
    for line in sys.stdin:
        request = json.loads(line)
        action = request.get("action")
        if LOG and action not in ("poll", "news", "news_images"):
            with open(LOG, "a") as handle:
                handle.write(line)
        if action == "shutdown":
            print(json.dumps({"closed": True}), flush=True)
            break
        print(json.dumps(act(action, request.get("payload") or {})), flush=True)
        # Simulates an engine that dies mid session.
        if SCENARIO == "dead" and action == "poll" and polls >= 2:
            sys.exit(1)


if __name__ == "__main__":
    main()
