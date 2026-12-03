"""Discover a STOVE game from public APIs and write its entry in games/catalog.json.

Usage: python3 -I tools/add_game.py <community>/<channel> [options]

Public lookups (no login): channel metadata, the channel board list and a sample of
each board's posts. With --install the version manifest is downloaded (from
--manifest-url or from `ember-engine --live-version`, which needs a STOVE QR login)
and the install section is derived from it. The tool never writes tokens and never
touches settings or the vault. Everything it prints under "Checklist" still needs a
human check before the entry is trusted.
"""
import argparse
import concurrent.futures
import gzip
import hashlib
import io
import json
import re
import shutil
import subprocess
import sys
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CATALOG = ROOT / "games/catalog.json"
LOCALES = [ROOT / "src/locales/en.json", ROOT / "src/locales/es.json"]
API = "https://api.onstove.com"
HEADERS = {"Accept": "application/json", "caller-id": "storee-cp", "X-Nation": "US", "X-Lang": "EN"}
STAFF_GRADES = ("official", "manager")
MANIFEST_LIMIT = 8 * 1024 * 1024
SDK_PACKED_LIMIT = 64 * 1024 * 1024
CDN_SUFFIX = ".game.onstove.com"
# Order in which categories are written (matches the existing catalog entries).
CATEGORY_ORDER = ["announcements", "updates", "incidents", "events", "teamNotes"]
# Board names that carry no meaning of their own and are ignored when matching.
NAME_FILLER = {"general", "game", "official", "live", "the", "and"}
# A board maps to a category only when its normalized name (filler removed) is one of
# these phrases. Plain substring matching would also catch "Closed Events" or "Event
# Winners", which are not the launcher's news categories.
CATEGORY_PHRASES = {
    "announcements": ["news", "notice", "notices", "announcement", "announcements", "news notices"],
    "updates": ["maintenance", "patch", "patches", "patch note", "patch notes", "update", "updates", "maintenance updates"],
    "incidents": ["known issue", "known issues", "known bug", "known bugs", "issue status", "bug status", "issues status"],
    "events": ["event", "events"],
    "teamNotes": ["developer", "developers", "developer note", "developer notes", "dev note", "dev notes", "gm note", "gm notes"],
}


class ToolError(Exception):
    pass


# ---------------------------------------------------------------- network

class _NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        return None


_opener = urllib.request.build_opener(_NoRedirect)


def http_get(url, limit, headers=None, timeout=30):
    """GET `url` over https without following redirects; at most `limit` bytes."""
    if urllib.parse.urlsplit(url).scheme != "https":
        raise ToolError(f"refusing non-https URL {url}")
    request = urllib.request.Request(url, headers=headers or {})
    last = None
    for _ in range(2):
        try:
            with _opener.open(request, timeout=timeout) as response:
                if response.status != 200:
                    raise ToolError(f"{url}: HTTP {response.status}")
                data = response.read(limit + 1)
            if len(data) > limit:
                raise ToolError(f"{url}: response larger than {limit} bytes")
            return data
        except urllib.error.HTTPError as e:
            raise ToolError(f"{url}: HTTP {e.code}") from None
        except (urllib.error.URLError, TimeoutError, OSError) as e:
            last = e
    raise ToolError(f"{url}: {last}")


def api_json(path):
    raw = http_get(API + path, 4 * 1024 * 1024, HEADERS)
    try:
        body = json.loads(raw)
    except ValueError:
        raise ToolError(f"{path}: not JSON") from None
    if not isinstance(body, dict) or body.get("code") != 0 or not isinstance(body.get("value"), dict):
        raise ToolError(f"{path}: unexpected response")
    return body["value"]


# ---------------------------------------------------------------- channel and boards

def fetch_channel(community, channel):
    value = api_json(f"/books/v2.0/channel/{urllib.parse.quote(community)}/{urllib.parse.quote(channel)}")
    return parse_channel(value, community, channel)


def parse_channel(value, community, channel):
    try:
        info = value["community_info"]
        terms = info["game_info"].get("terms_url")
        try:
            terms = validate_terms_url(terms, info["game_info"]["game_id"])
        except ToolError:
            terms = None
        return {
            "terms_url": terms,
            "stove_id": info["game_info"]["game_id"],
            "channel_seq": int(value["channel_seq"]),
            "language": value.get("default_lang") or "en",
            "title": info["community_name"],
            "page": f"https://page.onstove.com/{community}/{channel}/view/",
        }
    except (KeyError, TypeError, ValueError):
        raise ToolError("channel response lacks community_info.game_info.game_id / channel_seq") from None


def validate_terms_url(url, stove_id):
    """Return url when it is the game's terms page on policy.onstove.com, else raise ToolError."""
    if not isinstance(url, str) or len(url) > 512 or any(c <= " " or c == "\x7f" or c == "\\" for c in url):
        raise ToolError("terms URL has forbidden characters")
    u = urllib.parse.urlsplit(url)
    try:
        port = u.port
    except ValueError:
        raise ToolError("terms URL has an invalid port") from None
    if u.scheme != "https" or u.netloc != "policy.onstove.com":
        raise ToolError("terms URL must be https://policy.onstove.com")
    if u.username or u.password or port is not None or u.fragment or u.path not in ("", "/"):
        raise ToolError("terms URL must not carry credentials, port, path or fragment")
    if not re.fullmatch(r"[A-Za-z0-9_.=&-]+", u.query):
        raise ToolError("terms URL has an unexpected query")
    ids = [v for k, v in urllib.parse.parse_qsl(u.query, keep_blank_values=True) if k == "game_id"]
    if ids != [stove_id]:
        raise ToolError(f"terms URL game_id must be {stove_id}")
    return url


def fetch_board_list(channel_seq):
    """The endpoint the page.onstove.com SPA uses for the board list ("basic-list")."""
    value = api_json(f"/books/v2.0/channel/{channel_seq}/board/basic-list")
    return parse_board_list(value)


def parse_board_list(value):
    boards = []
    for b in value.get("list") or []:
        if b.get("use_yn", "Y") == "Y" and b.get("display_yn", "Y") == "Y":
            boards.append({"id": int(b["board_seq"]), "name": str(b.get("board_name", ""))})
    return boards


def sample_board(board_id):
    return api_json(
        f"/cwms/v3.0/article_group/BOARD/{board_id}/article/list"
        "?content_yn=N&summary_yn=Y&sort_type_code=LATEST&translation_yn=N&page=1&size=20"
    ).get("list") or []


def staff_grades(posts, channel_seq):
    """Grades seen on a board, or [] unless every sampled post is by staff of this channel."""
    if not posts:
        return []
    seen = set()
    for post in posts:
        grade = (post.get("user_info") or {}).get("channel_grade_code")
        if post.get("channel_seq") != channel_seq or grade not in STAFF_GRADES:
            return []
        seen.add(grade)
    return [g for g in STAFF_GRADES if g in seen]


def normalize_name(name):
    words = re.sub(r"[^a-z0-9]+", " ", name.lower()).split()
    return " ".join(w for w in words if w not in NAME_FILLER)


def category_for(name):
    n = normalize_name(name)
    for category, phrases in CATEGORY_PHRASES.items():
        if n in phrases:
            return category
    return None


def parse_board_override(text):
    m = re.fullmatch(r"(\d+)=([A-Za-z][A-Za-z0-9]*)(?::([a-z_]+(?:,[a-z_]+)*))?", text)
    if not m:
        raise ToolError(f"bad --board {text!r}; expected ID=category[:grade,grade]")
    grades = m.group(3).split(",") if m.group(3) else None
    return int(m.group(1)), m.group(2), grades


def choose_boards(boards, grades_by_id, overrides, preferred=()):
    """Return (selected, skipped). `selected` is [{id, category, grades}] in catalog order.

    One automatic board per category: when several staff boards map to the same category the
    one already in the catalog wins, else the lowest id; the rest are skipped (add with --board)."""
    selected = {}
    skipped = []
    for b in boards:
        if b["id"] in overrides:
            continue
        grades = grades_by_id.get(b["id"], [])
        category = category_for(b["name"])
        if not grades:
            skipped.append((b, "not a staff board"))
        elif category is None:
            skipped.append((b, "staff board without a category mapping (use --board)"))
        else:
            selected[b["id"]] = {"id": b["id"], "category": category, "grades": grades}
    by_category = {}
    for b in selected.values():
        by_category.setdefault(b["category"], []).append(b["id"])
    names = {b["id"]: b for b in boards}
    for ids in by_category.values():
        keep = next((i for i in ids if i in preferred), min(ids))
        for i in ids:
            if i != keep:
                del selected[i]
                skipped.append((names[i], "mapping duplicates an already selected board (use --board to add it)"))
    for board_id, (category, grades) in overrides.items():
        grades = grades or grades_by_id.get(board_id) or []
        if not grades:
            raise ToolError(f"--board {board_id}: no staff posts found; give grades explicitly ({board_id}={category}:official)")
        selected[board_id] = {"id": board_id, "category": category, "grades": grades}
    def order(b):
        c = b["category"]
        return (CATEGORY_ORDER.index(c) if c in CATEGORY_ORDER else len(CATEGORY_ORDER), c, b["id"])
    return sorted(selected.values(), key=order), skipped


def discover_boards(channel_seq, overrides, log, preferred=()):
    boards = fetch_board_list(channel_seq)
    log(f"Board list: GET {API}/books/v2.0/channel/{channel_seq}/board/basic-list ({len(boards)} boards)")
    def work(b):
        try:
            return b["id"], staff_grades(sample_board(b["id"]), channel_seq)
        except ToolError as e:
            log(f"  board {b['id']} not sampled: {e}")
            return b["id"], []
    with concurrent.futures.ThreadPoolExecutor(max_workers=8) as pool:
        grades_by_id = dict(pool.map(work, boards))
    explicit = {i: (c, g) for i, c, g in overrides}
    for i in explicit:
        if i not in grades_by_id:
            log(f"  warning: --board {i} is not in the channel's board list")
            try:
                grades_by_id[i] = staff_grades(sample_board(i), channel_seq)
            except ToolError:
                grades_by_id[i] = []
    return choose_boards(boards, grades_by_id, explicit, preferred)


# ---------------------------------------------------------------- manifest

def validate_manifest_url(url, stove_id):
    """Return (host, version) of an acceptable manifest URL."""
    if len(url) > 8192 or any(c <= " " or c == "\x7f" or c == "\\" for c in url):
        raise ToolError("manifest URL has forbidden characters")
    u = urllib.parse.urlsplit(url)
    host = u.hostname or ""
    if u.scheme != "https":
        raise ToolError("manifest URL must be https")
    if u.username or u.password or u.query or u.fragment or u.port not in (None, 443):
        raise ToolError("manifest URL must not carry credentials, port, query or fragment")
    if not host.endswith(CDN_SUFFIX) or len(host) <= len(CDN_SUFFIX) or not re.fullmatch(r"[a-z0-9.-]+", host):
        raise ToolError(f"manifest host must be *{CDN_SUFFIX}, got {host!r}")
    m = re.fullmatch(rf"/game/dpms_{re.escape(stove_id)}/{re.escape(stove_id)}_(\d+)\.json", u.path)
    if not m:
        raise ToolError(f"manifest path must be /game/dpms_{stove_id}/{stove_id}_<version>.json, got {u.path!r}")
    return host, int(m.group(1))


def safe_relative(path):
    """Port of the engine's safe_relative; `path` uses forward slashes. Raises ToolError."""
    parts = path.split("/")
    for p in parts:
        if (
            not p or p in (".", "..") or p.endswith((" ", "."))
            or any(c <= "\x1f" or c == "\x7f" or c in '\\:<>"?*' for c in p)
        ):
            raise ToolError(f"unsafe path {path!r}")
        stem = p.split(".")[0].upper()
        if stem in ("CON", "PRN", "AUX", "NUL") or re.fullmatch(r"(COM|LPT)[1-9]", stem):
            raise ToolError(f"reserved path {path!r}")
    return path


def clean_path(token):
    """Backslashes to forward slashes; reject absolute, drive-letter and `..` paths."""
    path = token.replace("\\", "/")
    if path.startswith("/") or re.match(r"^[A-Za-z]:", path):
        raise ToolError(f"absolute path in execution: {token!r}")
    return safe_relative(path)


def parse_execution(execution):
    tokens = execution.split()
    if not tokens:
        raise ToolError("manifest has an empty execution field")
    paths = [clean_path(t) for t in tokens]
    return paths[0], paths[1:]


def parse_manifest(raw, stove_id, version):
    """Validate with the engine's dpms-v1 rules; return (manifest, records). Raises ToolError."""
    if len(raw) > MANIFEST_LIMIT:
        raise ToolError("manifest larger than 8 MiB")
    try:
        manifest = json.loads(raw)
    except ValueError:
        raise ToolError("manifest is not JSON") from None
    if not isinstance(manifest, dict) or manifest.get("service_code") != stove_id or manifest.get("version_no") != version:
        raise ToolError("manifest service_code/version_no do not match the requested game and version")
    files = manifest.get("files")
    if not isinstance(files, list) or len(files) > 100000:
        raise ToolError("manifest has no usable files list")

    def integer(v):
        if isinstance(v, int) and not isinstance(v, bool) and v >= 0:
            return v
        if isinstance(v, str) and v.isascii() and v.isdigit():
            return int(v)
        raise ToolError("manifest has invalid numeric metadata")

    startpos = integer(manifest.get("startpos", 0))
    ids, seen, records = set(), set(), []
    size = packed = 0
    for rec in files:
        if not isinstance(rec, str) or len(rec) > 8192:
            raise ToolError("manifest record is not a string or is too long")
        f = [s.strip() for s in rec.split("|")]
        if len(f) < 3 or not f[0].isascii() or not f[0].isdigit() or f[0] in ids:
            raise ToolError(f"manifest record has duplicate or invalid id: {rec[:60]!r}")
        ids.add(f[0])
        kind = f[1]
        path = f[2][1:] if f[2].startswith("/") else f[2]
        try:
            safe_relative(path)
        except ToolError as e:
            raise ToolError(f"manifest: {e}") from None
        if path.casefold() in seen:
            raise ToolError(f"manifest has duplicate path {path!r}")
        seen.add(path.casefold())
        item = {"kind": kind, "path": path}
        if kind == "F":
            if len(f) not in (12, 13, 16) or f[5] != "gz":
                raise ToolError(f"{path}: record is not a gz file record the engine accepts")
            tails = {12: ["a", ""], 13: ["a", "", ""], 16: ["a", "", "", "", "0", ""]}
            if f[10:] != tails[len(f)]:
                raise ToolError(f"{path}: unsupported hash profile")
            for i in (3, 4, 6, 7):
                if not f[i].isascii() or not f[i].isdigit():
                    raise ToolError(f"{path}: invalid package coordinate")
            for i in (8, 9):
                if not re.fullmatch(r"[0-9a-fA-F]{32}", f[i]):
                    raise ToolError(f"{path}: invalid package hash")
            item.update(build=int(f[3]), chunk=int(f[4]), size=int(f[6]), packed_size=int(f[7]),
                        md5=f[8].lower(), packed_md5=f[9].lower(), startpos=startpos)
            size += item["size"]
            packed += item["packed_size"]
        elif kind == "D":
            if len(f) != 3:
                raise ToolError(f"{path}: invalid directory record")
        elif kind == "G":
            if not (len(f) == 3 or (len(f) == 16 and all(not s for s in f[3:14]) and f[14:] == ["0", ""])):
                raise ToolError(f"{path}: invalid generated record")
        elif kind == "R":
            if not (len(f) == 3 or (len(f) == 4 and f[3] == "")):
                raise ToolError(f"{path}: invalid deletion record")
        else:
            raise ToolError(f"{path}: unsupported record kind {kind!r}")
        records.append(item)
    if integer(manifest.get("extract_size")) != size or integer(manifest.get("packed_size")) != packed:
        raise ToolError("manifest extract_size/packed_size do not match its records")
    return manifest, records


def package_url(host, stove_id, item):
    """Same rule as download.rs `package_url`."""
    build, chunk, start = item["build"], item["chunk"], item["startpos"]
    suffix = f"v{start}/{build}_{chunk}.gz" if start > build else f"v{build}/{chunk}.gz"
    return f"https://{host}/game/dpms_{stove_id}/{suffix}"


def sdk_hash(packed, item):
    """Check the downloaded chunk against the record and return the sha256 of the file."""
    if len(packed) != item["packed_size"] or hashlib.md5(packed).hexdigest() != item["packed_md5"]:
        raise ToolError("downloaded SDK chunk does not match the manifest packed size/md5")
    try:
        with gzip.GzipFile(fileobj=io.BytesIO(packed)) as z:
            data = z.read(item["size"] + 1)
    except (OSError, EOFError):
        raise ToolError("SDK chunk is not valid gzip") from None
    if len(data) != item["size"] or hashlib.md5(data).hexdigest() != item["md5"]:
        raise ToolError("SDK md5/size mismatch after gunzip; refusing to hash it")
    return hashlib.sha256(data).hexdigest()


def detect_anticheat(records, boot_files):
    f_paths = [r["path"] for r in records if r["kind"] == "F"]
    xigncode = any(re.fullmatch(r"xnina.*\.xem", p.rsplit("/", 1)[-1], re.I) for p in f_paths)
    shield = any(b.rsplit("/", 1)[-1] == "ssr-stove-shield.exe" for b in boot_files)
    if xigncode and shield:
        raise ToolError("both XIGNCODE3 and STOVE Shield files found; decide by hand")
    if xigncode:
        return "xigncode3"
    if shield:
        return "stove-shield"
    raise ToolError("no known anti-cheat found (xnina*.xem or ssr-stove-shield.exe); extend the anticheat enum "
                    "in games.rs and the catalog docs before adding this game")


def process_hints(loader, folder):
    stem = loader.rsplit("/", 1)[-1].rsplit(".", 1)[0].lower()
    pieces = [p for p in stem.split("_") if p and p not in ("ucldr", "gl", "loader", "x64", "x86", "kr", "global")]
    hints = []
    for h in pieces + [folder.lower()]:
        if h not in hints:
            hints.append(h)
    return hints


def derive_install(manifest, records, host, stove_id, existing, folder, sdk_sha256_for):
    """Build the install section. `sdk_sha256_for(item)` downloads and hashes the SDK record."""
    loader, launch_args = parse_execution(manifest.get("execution", ""))
    # Keep the catalog's spelling when it only differs in case from the manifest.
    if (existing or {}).get("loader", "").casefold() == loader.casefold():
        loader = existing["loader"]
    old_args = (existing or {}).get("launch_args", [])
    launch_args = [next((o for o in old_args if o.casefold() == a.casefold()), a) for a in launch_args]
    files = {r["path"].casefold(): r for r in records if r["kind"] == "F"}
    sdk_records = [r for r in records if r["kind"] == "F" and r["path"].rsplit("/", 1)[-1].lower() == "basesdk.dll"]
    if len(sdk_records) != 1:
        raise ToolError(f"expected exactly one BaseSDK.dll file record, found {len(sdk_records)}")
    sdk = sdk_records[0]
    notes = []
    for p in [loader, *launch_args]:
        if p.casefold() not in files:
            notes.append(f"execution names {p} but the manifest has no file record for it")
    boot_files = []
    for p in [sdk["path"], loader, *launch_args]:
        if p.lower() not in boot_files:
            boot_files.append(p.lower())
    anticheat = detect_anticheat(records, boot_files)
    sdk_dir = sdk["path"].rsplit("/", 1)[0] + "/" if "/" in sdk["path"] else ""
    old = existing or {}
    dependencies = list(old.get("dependencies", []))
    webview = [r["path"] for r in records if r["kind"] == "F" and r["path"].rsplit("/", 1)[-1].lower() == "webview2loader.dll"]
    if webview and "webview2" not in dependencies:
        dependencies.append("webview2")
    if webview and not any(w.lower() == (sdk_dir + "webview2loader.dll").lower() for w in webview):
        notes.append(f"WebView2Loader.dll is at {webview[0]}, not next to the SDK ({sdk_dir or 'game root'}); the engine looks next to the SDK")
    if "webview2" in dependencies and not webview:
        notes.append("webview2 kept from the existing entry; this manifest has no WebView2Loader.dll file record")
    new_hash = sdk_sha256_for(sdk)
    supported = list(old.get("sdk_supported", []))
    if new_hash not in supported:
        supported.append(new_hash)
    hints = process_hints(loader, folder)
    for h in old.get("process_hints", []):
        if h not in hints:
            hints.append(h)
    install = {
        "folder": folder,
        "loader": loader,
        "sdk": sdk["path"],
        "boot_files": boot_files,
        "cdn": host,
        "sdk_fresh_install": new_hash,
        "sdk_supported": supported,
        "process_hints": hints,
        "upf": old.get("upf") or {"locale": "kr", "type_code": 1},
        "manifest_format": "dpms-v1",
        "launch": "stove-loader",
    }
    if launch_args:
        install["launch_args"] = launch_args
    install["anticheat"] = anticheat
    install["dependencies"] = dependencies
    runtimes = {k: manifest.get(k) for k in ("vcredist", "directx", "dotnet") if manifest.get(k)}
    return install, runtimes, notes


# ---------------------------------------------------------------- catalog

def hero_lines(title):
    words = title.upper().split()
    if len(words) <= 1:
        return words or [title.upper()]
    cut = (len(words) + 1) // 2
    return [" ".join(words[:cut]), " ".join(words[cut:])]


def slug(title):
    return re.sub(r"[^a-z0-9]+", "-", title.lower()).strip("-")


def build_entry(existing, game_id, stove_id, title, news, install, experimental, terms_url=None):
    entry = {"id": game_id, "stove_id": stove_id, "title": title}
    old = existing or {}
    entry["brand"] = old.get("brand") or {"publisher": "STOVE", "hero": hero_lines(title)}
    if experimental or old.get("experimental"):
        entry["experimental"] = True
    entry["news"] = news
    if terms_url:
        entry["terms_url"] = terms_url
    if install is not None:
        entry["install"] = install
    elif "install" in old:
        entry["install"] = old["install"]
    for key, value in old.items():
        entry.setdefault(key, value)
    return entry


def upsert(catalog, entry):
    """Replace the game with the same id (keeping its position) or append; others untouched."""
    games = catalog["games"]
    for i, g in enumerate(games):
        if g.get("id") == entry["id"]:
            games[i] = entry
            return "replaced"
        if g.get("stove_id") == entry["stove_id"]:
            raise ToolError(f"stove_id {entry['stove_id']} already belongs to game id {g.get('id')!r}; pass --id {g.get('id')}")
    games.append(entry)
    return "inserted"


def _inline(value):
    if isinstance(value, dict):
        if not value:
            return "{}"
        return "{ " + ", ".join(f"{json.dumps(k, ensure_ascii=False)}: {_inline(v)}" for k, v in value.items()) + " }"
    if isinstance(value, list):
        return "[" + ", ".join(_inline(v) for v in value) + "]"
    return json.dumps(value, ensure_ascii=False)


def dump_json(value, level=0, prefix_width=0, width=80):
    """2-space JSON in prettier's style: a value that fits on its line stays on one line."""
    pad = "  " * level
    one = _inline(value)
    if not isinstance(value, (dict, list)) or len(one) + len(pad) + prefix_width <= width and level > 0:
        return one
    if isinstance(value, dict):
        rows = []
        for k, v in value.items():
            key = json.dumps(k, ensure_ascii=False) + ": "
            rows.append(f"{pad}  {key}{dump_json(v, level + 1, len(key) + 1)}")
        return "{\n" + ",\n".join(rows) + f"\n{pad}}}"
    rows = [f"{pad}  {dump_json(v, level + 1, 1)}" for v in value]
    return "[\n" + ",\n".join(rows) + f"\n{pad}]"


def write_catalog(path, catalog, log):
    path.write_text(dump_json(catalog) + "\n", encoding="utf-8")
    npx = shutil.which("npx")
    if not npx:
        log("npx not found; run `npx prettier --write games/catalog.json` before committing")
        return
    result = subprocess.run([npx, "--no-install", "prettier", "--write", str(path)], cwd=ROOT,
                            capture_output=True, text=True)
    if result.returncode:
        log("prettier failed; run `npx prettier --write games/catalog.json` before committing")


# ---------------------------------------------------------------- engine / manifest retrieval

def default_engine():
    for rel in ("engine/rust/target/release/ember-engine", "engine/rust/target/debug/ember-engine",
                "src-tauri/engine/stove-engine"):
        p = ROOT / rel
        if p.is_file():
            return p
    raise ToolError("no engine binary found; build one or pass --engine")


def live_manifest_url(engine, stove_id):
    """Run `<engine> --live-version <id>`; stderr (QR instructions) goes straight to the terminal."""
    result = subprocess.run([str(engine), "--live-version", stove_id], stdout=subprocess.PIPE, stderr=None, text=True)
    if result.returncode:
        raise ToolError(f"{engine} --live-version failed (exit {result.returncode})")
    lines = [l for l in result.stdout.splitlines() if l.strip()]
    if len(lines) != 1:
        raise ToolError("engine printed unexpected output")
    try:
        info = json.loads(lines[0])
        return info["manifest_url"]
    except (ValueError, KeyError, TypeError):
        raise ToolError("engine output is not the expected JSON line") from None


# ---------------------------------------------------------------- main flow

def locale_keys():
    keys = []
    for p in LOCALES:
        try:
            keys.append(set(json.loads(p.read_text(encoding="utf-8"))))
        except (OSError, ValueError):
            keys.append(set())
    return keys


def checklist(entry, news, runtimes, notes, existing, missing_locale):
    items = []
    for category in sorted({b["category"] for b in news["boards"]}):
        for lang, missing in missing_locale.items():
            if f"news.category.{category}" in missing:
                items.append(f"add `news.category.{category}` to src/locales/{lang}.json")
    brand = entry["brand"]
    if not brand.get("artwork"):
        items.append("brand has no artwork (add a file under public/ and `artwork`)")
    if not brand.get("tagline"):
        items.append("brand has no tagline (needs both en and es)")
    if brand.get("publisher") == "STOVE" and not existing:
        items.append("brand.publisher/hero are placeholders; set the real publisher and title lines")
    if not entry.get("terms_url"):
        items.append("no terms_url (community_info.game_info.terms_url was missing or invalid); players cannot be sent to accept the terms")
    install = entry.get("install")
    if install:
        if entry.get("experimental"):
            items.append(f"game is marked experimental (anti-cheat {install['anticheat']}); untested on Linux until someone launches it")
        items.append(f"SDK {install['sdk']} hash {install['sdk_fresh_install'][:12]}... needs a real launch test before it is trusted")
        items.append(f"confirm the official install folder name ({install['folder']})")
        items.append(f"upf defaults {json.dumps(install['upf'])} were copied, not verified for this game")
        items.append(f"dependencies: {install['dependencies']}")
        if runtimes:
            items.append(f"manifest requires {runtimes}; the launcher does not install VC++/DirectX/.NET itself")
        if len(install["sdk_supported"]) == 1:
            items.append("sdk_supported holds only the hash seen now; vet older/newer SDK builds separately")
    else:
        items.append("no install section (news only); re-run with --install to add it")
    items.extend(notes)
    return items


def run(args, log=print):
    try:
        community, channel = args.target.split("/")
        if not (re.fullmatch(r"[A-Za-z0-9_-]+", community) and re.fullmatch(r"[A-Za-z0-9_-]+", channel)):
            raise ValueError
    except ValueError:
        raise ToolError("target must be <community_key>/<channel_key>") from None
    info = fetch_channel(community, channel)
    stove_id, title = info["stove_id"], args.title or info["title"]
    log(f"Channel: {stove_id}, channel_seq {info['channel_seq']}, language {info['language']}, title {title!r}")
    overrides = [parse_board_override(b) for b in args.board]
    catalog = json.loads(CATALOG.read_text(encoding="utf-8"))
    known = next((g for g in catalog["games"] if g.get("stove_id") == stove_id), None)
    preferred = {b["id"] for b in ((known or {}).get("news") or {}).get("boards", [])}
    selected, skipped = discover_boards(info["channel_seq"], overrides, log, preferred)
    if not selected:
        raise ToolError("no news boards found; pass --board ID=category[:grades]")
    log("Boards selected:")
    for b in selected:
        log(f"  {b['id']:>7} {b['category']:<14} {b['grades']}")
    log("Boards skipped (staff boards without a mapping are listed; user boards are counted):")
    for b, why in skipped:
        if "mapping" in why:
            log(f"  {b['id']:>7} {b['name']!r}: {why}")
    log(f"  {sum(1 for _, w in skipped if 'mapping' not in w)} other boards are user boards or empty")
    news = {"channel": info["channel_seq"], "language": info["language"], "page": info["page"], "boards": selected}

    game_id = args.id or next((g["id"] for g in catalog["games"] if g.get("stove_id") == stove_id), None) or slug(title)
    existing = next((g for g in catalog["games"] if g.get("id") == game_id), None)
    if existing and existing.get("stove_id") != stove_id:
        raise ToolError(f"id {game_id!r} already belongs to {existing.get('stove_id')}")

    install = runtimes = None
    notes = []
    if args.install:
        old_install = (existing or {}).get("install") or {}
        if args.manifest_url:
            url = args.manifest_url
        else:
            engine = Path(args.engine) if args.engine else default_engine()
            url = live_manifest_url(engine, stove_id)
        host, version = validate_manifest_url(url, stove_id)
        log(f"Manifest: {url}")
        manifest, records = parse_manifest(http_get(url, MANIFEST_LIMIT), stove_id, version)
        folder = args.folder or old_install.get("folder") or re.sub(r"\s+", "", title)

        def fetch_sdk(item):
            packed = http_get(package_url(host, stove_id, item), SDK_PACKED_LIMIT, timeout=120)
            return sdk_hash(packed, item)

        install, runtimes, notes = derive_install(manifest, records, host, stove_id, old_install, folder, fetch_sdk)
        if old_install.get("sdk_fresh_install") and old_install["sdk_fresh_install"] != install["sdk_fresh_install"]:
            notes.append(f"sdk_fresh_install changes from {old_install['sdk_fresh_install'][:12]}... to {install['sdk_fresh_install'][:12]}... (version {version})")
        if old_install.get("anticheat") and old_install["anticheat"] != install["anticheat"]:
            notes.append(f"anticheat differs from the existing entry ({old_install['anticheat']})")
    entry = build_entry(existing, game_id, stove_id, title, news, install,
                        bool(install and install["anticheat"] != "stove-shield"), info["terms_url"])
    en, es = locale_keys()
    missing = {"en": {f"news.category.{b['category']}" for b in selected} - en,
               "es": {f"news.category.{b['category']}" for b in selected} - es}
    if args.dry_run:
        log("Dry run, entry:")
        log(json.dumps(entry, indent=2, ensure_ascii=False))
    else:
        result = upsert(catalog, entry)
        write_catalog(CATALOG, catalog, log)
        log(f"{result} {game_id} in games/catalog.json")
    log("Checklist:")
    for item in checklist(entry, news, runtimes, notes, existing, missing):
        log(f"  [ ] {item}")
    return entry


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    p.add_argument("target", help="<community_key>/<channel_key>, e.g. epicseven/global")
    p.add_argument("--id", help="catalog/UI id (default: existing id for the STOVE id, else slug of the title)")
    p.add_argument("--title")
    p.add_argument("--board", action="append", default=[], metavar="ID=category[:grades]",
                   help="force a board/category (grades comma separated); repeatable")
    p.add_argument("--install", action="store_true", help="also derive the install section from the version manifest")
    p.add_argument("--manifest-url", help="manifest URL (skips the QR login done by the engine)")
    p.add_argument("--engine", help="engine binary used for --live-version")
    p.add_argument("--folder", help="install folder name")
    p.add_argument("--dry-run", action="store_true", help="print the entry instead of writing the catalog")
    args = p.parse_args(argv)
    if (args.manifest_url or args.engine or args.folder) and not args.install:
        p.error("--manifest-url, --engine and --folder need --install")
    try:
        run(args)
    except ToolError as e:
        print(f"error: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
