"""Offline tests for tools/add_game.py (fixtures only, no network)."""
import gzip
import hashlib
import importlib.util
import json
import tempfile
import unittest
from pathlib import Path
from unittest import mock

TOOL = Path(__file__).resolve().parents[1] / "tools/add_game.py"
spec = importlib.util.spec_from_file_location("add_game", TOOL)
ag = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ag)

SID = "STOVE_FAKE"
SDK = b"fake sdk contents" * 10
SDK_PACKED = gzip.compress(SDK)


def record(i, path, build=3, chunk=1, data=b"x", packed=None):
    packed = packed if packed is not None else gzip.compress(data)
    return (f"{i} | F | {path} | {build} | {chunk} | gz | {len(data)} | {len(packed)} | "
            f"{hashlib.md5(data).hexdigest()} | {hashlib.md5(packed).hexdigest()} | a |  |")


def manifest(execution="bin\\ucldr_Fake_GL_loader_x64.exe bin\\Fake.exe", extra=(), version=7):
    files = [
        record(1, "/bin/BaseSDK.dll", data=SDK, packed=SDK_PACKED),
        record(2, "/bin/ucldr_Fake_GL_loader_x64.exe", chunk=2),
        record(3, "/bin/Fake.exe", chunk=3),
        *extra,
    ]
    extract = sum(len(SDK) if "BaseSDK" in f else 1 for f in files)
    packed = sum(len(SDK_PACKED) if "BaseSDK" in f else len(gzip.compress(b"x")) for f in files)
    return {"service_code": SID, "version_no": version, "execution": execution, "files": files,
            "extract_size": str(extract), "packed_size": str(packed), "startpos": "0", "vcredist": "VS 2022"}


def parsed(**kw):
    m = manifest(**kw)
    return ag.parse_manifest(json.dumps(m).encode(), SID, m["version_no"])


class Execution(unittest.TestCase):
    def test_split_and_backslashes(self):
        self.assertEqual(ag.parse_execution("bin\\ldr.exe bin\\Fake.exe"), ("bin/ldr.exe", ["bin/Fake.exe"]))
        self.assertEqual(ag.parse_execution("ldr.exe"), ("ldr.exe", []))
        self.assertEqual(ag.parse_execution("ldr.exe a.exe  b.exe"), ("ldr.exe", ["a.exe", "b.exe"]))

    def test_rejects_unsafe_paths(self):
        for bad in ["", "/abs/ldr.exe", "C:\\ldr.exe", "..\\ldr.exe", "bin\\..\\ldr.exe", "ldr.exe ..\\x.exe",
                    "ldr.exe /etc/passwd", "bin//ldr.exe", "con.exe"]:
            with self.assertRaises(ag.ToolError, msg=bad):
                ag.parse_execution(bad)


class Boards(unittest.TestCase):
    def test_name_mapping(self):
        cases = {"General News": "announcements", "Announcements": "announcements", "Game Maintenance": "updates",
                 "Updates": "updates", "Known Issues": "incidents", "Events": "events",
                 "Developer Notes": "teamNotes", "GM Notes\u200b": "teamNotes", "Closed Events": None,
                 "Event Winners": None, "Bug Reports": None, "GM Board": None, "Fanart": None}
        for name, category in cases.items():
            self.assertEqual(ag.category_for(name), category, name)

    def test_staff_grades(self):
        def post(grade, seq=5):
            return {"channel_seq": seq, "user_info": {"channel_grade_code": grade}}
        self.assertEqual(ag.staff_grades([post("manager"), post("official")], 5), ["official", "manager"])
        self.assertEqual(ag.staff_grades([post("official"), post("grade_2")], 5), [])
        self.assertEqual(ag.staff_grades([post("official", seq=6)], 5), [])
        self.assertEqual(ag.staff_grades([], 5), [])

    def boards(self):
        names = {1: "General News", 2: "Game Maintenance", 3: "Events", 4: "Developer Notes", 5: "Fanart",
                 6: "Closed Events", 7: "Developer Notes", 8: "Known Issues"}
        return [{"id": i, "name": n} for i, n in names.items()]

    def test_selection_and_skips(self):
        grades = {1: ["official"], 2: ["official"], 3: ["official", "manager"], 4: ["official"], 5: [],
                  6: ["manager"], 7: ["official"], 8: ["official"]}
        selected, skipped = ag.choose_boards(self.boards(), grades, {})
        self.assertEqual([(b["id"], b["category"]) for b in selected],
                         [(1, "announcements"), (2, "updates"), (8, "incidents"), (3, "events"), (4, "teamNotes")])
        self.assertEqual([b for b in selected if b["id"] == 3][0]["grades"], ["official", "manager"])
        reasons = {b["id"]: why for b, why in skipped}
        self.assertIn("mapping", reasons[6])
        self.assertIn("duplicates", reasons[7])
        self.assertEqual(reasons[5], "not a staff board")

    def test_preferred_duplicate_wins(self):
        grades = {4: ["official"], 7: ["official"]}
        selected, _ = ag.choose_boards(self.boards(), grades, {}, preferred={7})
        self.assertEqual([b["id"] for b in selected], [7])

    def test_overrides(self):
        grades = {1: ["official"], 5: ["official"], 6: ["manager"]}
        over = {5: ("teamNotes", None), 1: ("updates", ["official", "manager"]), 6: ("events", None)}
        selected, _ = ag.choose_boards(self.boards(), grades, over)
        got = {b["id"]: (b["category"], b["grades"]) for b in selected}
        self.assertEqual(got[5], ("teamNotes", ["official"]))
        self.assertEqual(got[1], ("updates", ["official", "manager"]))
        self.assertEqual(got[6], ("events", ["manager"]))
        with self.assertRaises(ag.ToolError):
            ag.choose_boards(self.boards(), {}, {5: ("events", None)})

    def test_override_parsing(self):
        self.assertEqual(ag.parse_board_override("12=events:official,manager"), (12, "events", ["official", "manager"]))
        self.assertEqual(ag.parse_board_override("12=events"), (12, "events", None))
        with self.assertRaises(ag.ToolError):
            ag.parse_board_override("events=12")

    def test_parse_channel_and_board_list(self):
        info = ag.parse_channel({"channel_seq": 126, "default_lang": "en", "community_info": {
            "community_name": "Fake", "game_info": {"game_id": SID}}}, "fake", "global")
        self.assertEqual((info["stove_id"], info["channel_seq"], info["page"]),
                         (SID, 126, "https://page.onstove.com/fake/global/view/"))
        boards = ag.parse_board_list({"list": [{"board_seq": 1, "board_name": "A", "use_yn": "Y", "display_yn": "Y"},
                                               {"board_seq": 2, "board_name": "B", "use_yn": "N"}]})
        self.assertEqual(boards, [{"id": 1, "name": "A"}])


class TermsUrl(unittest.TestCase):
    OK = f"https://policy.onstove.com?inflow_path=CP_PAGE&game_id={SID}"

    def channel(self, terms):
        game_info = {"game_id": SID}
        if terms is not None:
            game_info["terms_url"] = terms
        return ag.parse_channel({"channel_seq": 1, "community_info": {"community_name": "F", "game_info": game_info}},
                                "fake", "global")

    def test_valid_url_is_extracted(self):
        self.assertEqual(ag.validate_terms_url(self.OK, SID), self.OK)
        self.assertEqual(self.channel(self.OK)["terms_url"], self.OK)

    def test_missing_or_invalid_url_is_omitted(self):
        for bad in [None, "", self.OK.replace("https", "http"),
                    self.OK.replace("policy.onstove.com", "evil.example"),
                    self.OK.replace("policy.onstove.com", "policy.onstove.com.evil.example"),
                    self.OK.replace("//", "//user@"),
                    self.OK.replace("policy.onstove.com", "policy.onstove.com:8443"),
                    self.OK + "#x",
                    self.OK.replace("?", "/x?"),
                    self.OK.replace(SID, "STOVE_OTHER"),
                    self.OK + "&game_id=STOVE_OTHER",
                    "https://policy.onstove.com?inflow_path=CP_PAGE"]:
            self.assertIsNone(self.channel(bad)["terms_url"], bad)
            if bad:
                with self.assertRaises(ag.ToolError):
                    ag.validate_terms_url(bad, SID)

    def test_entry_and_checklist(self):
        entry = ag.build_entry(None, "fake", SID, "Fake", {"channel": 1}, None, False, self.OK)
        self.assertEqual(list(entry), ["id", "stove_id", "title", "brand", "news", "terms_url"])
        news = {"boards": []}
        missing = {"en": set(), "es": set()}
        self.assertFalse(any("terms_url" in i for i in ag.checklist(entry, news, None, [], None, missing)))
        entry.pop("terms_url")
        self.assertTrue(any("terms_url" in i for i in ag.checklist(entry, news, None, [], None, missing)))


class ManifestChecks(unittest.TestCase):
    def test_url_validation(self):
        ok = f"https://fake-dl.game.onstove.com/game/dpms_{SID}/{SID}_7.json"
        self.assertEqual(ag.validate_manifest_url(ok, SID), ("fake-dl.game.onstove.com", 7))
        for bad in [ok.replace("https", "http"),
                    ok.replace("game.onstove.com", "evil.example"),
                    ok.replace("fake-dl.game", "game"),
                    ok.replace("fake-dl.game.onstove.com", "fake-dl.game.onstove.com.evil.example"),
                    ok.replace("/game/dpms_", "/x/dpms_"),
                    ok.replace("_7.json", "_7.json?x=1"),
                    ok.replace("_7.json", "_x.json"),
                    ok.replace(f"dpms_{SID}", "dpms_STOVE_OTHER"),
                    ok.replace("fake-dl", "user@fake-dl"),
                    ok.replace(".onstove.com/", ".onstove.com:8443/"),
                    ok.replace("/game/", "/game/../game/")]:
            with self.assertRaises(ag.ToolError, msg=bad):
                ag.validate_manifest_url(bad, SID)

    def test_parse_ok_and_rejections(self):
        m, records = parsed()
        self.assertEqual(len([r for r in records if r["kind"] == "F"]), 3)
        base = manifest()
        for mutate in (
            lambda m: m.update(version_no=8),
            lambda m: m.update(service_code="STOVE_X"),
            lambda m: m.update(extract_size="1"),
            lambda m: m["files"].append(m["files"][0].replace("1 |", "9 |", 1)),  # duplicate path
            lambda m: m["files"].append("9 | F | /a.bin | 3 | 9 | zip | 1 | 1 | " + "0" * 32 + " | " + "0" * 32 + " | a |  |"),
            lambda m: m["files"].append("9 | X | /a.bin"),
            lambda m: m["files"].append("9 | F | /../a.bin | 3 | 9 | gz | 1 | 1 | " + "0" * 32 + " | " + "0" * 32 + " | a |  |"),
        ):
            m2 = json.loads(json.dumps(base))
            mutate(m2)
            with self.assertRaises(ag.ToolError):
                ag.parse_manifest(json.dumps(m2).encode(), SID, 7)
        with self.assertRaises(ag.ToolError):
            ag.parse_manifest(b"x" * (ag.MANIFEST_LIMIT + 1), SID, 7)

    def test_package_url_matches_engine_rule(self):
        item = {"build": 54, "chunk": 4, "startpos": 0}
        self.assertEqual(ag.package_url("h.game.onstove.com", SID, item),
                         f"https://h.game.onstove.com/game/dpms_{SID}/v54/4.gz")
        item["startpos"] = 60
        self.assertEqual(ag.package_url("h.game.onstove.com", SID, item),
                         f"https://h.game.onstove.com/game/dpms_{SID}/v60/54_4.gz")


class SdkHash(unittest.TestCase):
    def item(self, **kw):
        item = {"packed_size": len(SDK_PACKED), "packed_md5": hashlib.md5(SDK_PACKED).hexdigest(),
                "size": len(SDK), "md5": hashlib.md5(SDK).hexdigest()}
        item.update(kw)
        return item

    def test_ok(self):
        self.assertEqual(ag.sdk_hash(SDK_PACKED, self.item()), hashlib.sha256(SDK).hexdigest())

    def test_md5_mismatch_rejected(self):
        with self.assertRaises(ag.ToolError):
            ag.sdk_hash(SDK_PACKED, self.item(md5="0" * 32))
        with self.assertRaises(ag.ToolError):
            ag.sdk_hash(SDK_PACKED, self.item(size=len(SDK) - 1))
        with self.assertRaises(ag.ToolError):
            ag.sdk_hash(SDK_PACKED, self.item(packed_md5="0" * 32))
        with self.assertRaises(ag.ToolError):
            ag.sdk_hash(b"not gzip", self.item(packed_size=8, packed_md5=hashlib.md5(b"not gzip").hexdigest()))


class Install(unittest.TestCase):
    def derive(self, existing=None, **kw):
        m, records = parsed(**kw)
        return ag.derive_install(m, records, "fake-dl.game.onstove.com", SID, existing, "Fake",
                                 lambda item: ag.sdk_hash(SDK_PACKED, item))

    def test_derivation(self):
        install, runtimes, _ = self.derive(extra=[
            record(4, "/bin/xnina_x64.xem", chunk=4), record(5, "/bin/WebView2Loader.dll", chunk=5)])
        self.assertEqual(install["loader"], "bin/ucldr_Fake_GL_loader_x64.exe")
        self.assertEqual(install["launch_args"], ["bin/Fake.exe"])
        self.assertEqual(install["sdk"], "bin/BaseSDK.dll")
        self.assertEqual(install["boot_files"], ["bin/basesdk.dll", "bin/ucldr_fake_gl_loader_x64.exe", "bin/fake.exe"])
        self.assertEqual(install["sdk_fresh_install"], hashlib.sha256(SDK).hexdigest())
        self.assertEqual(install["sdk_supported"], [install["sdk_fresh_install"]])
        self.assertEqual(install["anticheat"], "xigncode3")
        self.assertEqual(install["dependencies"], ["webview2"])
        self.assertEqual(install["process_hints"], ["fake"])
        self.assertEqual(runtimes, {"vcredist": "VS 2022"})

    def test_anticheat_detection(self):
        recs = [{"kind": "F", "path": "bin/XNINA_x64.xem"}]
        self.assertEqual(ag.detect_anticheat(recs, ["a.exe"]), "xigncode3")
        self.assertEqual(ag.detect_anticheat([{"kind": "R", "path": "xnina.xem"}], ["bin/ssr-stove-shield.exe"]),
                         "stove-shield")
        with self.assertRaises(ag.ToolError):
            ag.detect_anticheat([], ["a.exe"])
        with self.assertRaises(ag.ToolError):
            ag.detect_anticheat(recs, ["ssr-stove-shield.exe"])

    def test_unknown_anticheat_stops(self):
        with self.assertRaises(ag.ToolError):
            self.derive()

    def test_existing_hashes_and_case_kept(self):
        old = {"sdk_supported": ["a" * 64], "loader": "bin/ucldr_fake_gl_loader_x64.exe", "dependencies": ["webview2"],
               "upf": {"locale": "en", "type_code": 2}, "process_hints": ["old"]}
        install, _, notes = self.derive(old, extra=[record(4, "/bin/xnina.xem", chunk=4)])
        self.assertEqual(install["sdk_supported"], ["a" * 64, hashlib.sha256(SDK).hexdigest()])
        self.assertEqual(install["loader"], "bin/ucldr_fake_gl_loader_x64.exe")
        self.assertEqual(install["upf"], {"locale": "en", "type_code": 2})
        self.assertEqual(install["process_hints"], ["fake", "old"])
        self.assertTrue(any("webview2 kept" in n for n in notes))

    def test_requires_single_sdk(self):
        m = manifest()
        m["files"] = [f for f in m["files"] if "BaseSDK" not in f]
        m["extract_size"], m["packed_size"] = "2", str(2 * len(gzip.compress(b"x")))
        _, records = ag.parse_manifest(json.dumps(m).encode(), SID, 7)
        with self.assertRaises(ag.ToolError):
            ag.derive_install(m, records, "h.game.onstove.com", SID, None, "Fake", lambda i: "x")


class CatalogWrite(unittest.TestCase):
    def catalog(self):
        return {"games": [{"id": "a", "stove_id": "STOVE_A", "title": "A"}, {"id": "b", "stove_id": "STOVE_B", "title": "B"}]}

    def test_insert_and_replace_preserve_others(self):
        cat = self.catalog()
        self.assertEqual(ag.upsert(cat, {"id": "c", "stove_id": "STOVE_C", "title": "C"}), "inserted")
        self.assertEqual([g["id"] for g in cat["games"]], ["a", "b", "c"])
        self.assertEqual(ag.upsert(cat, {"id": "a", "stove_id": "STOVE_A", "title": "A2"}), "replaced")
        self.assertEqual([(g["id"], g["title"]) for g in cat["games"]], [("a", "A2"), ("b", "B"), ("c", "C")])
        with self.assertRaises(ag.ToolError):
            ag.upsert(cat, {"id": "z", "stove_id": "STOVE_B", "title": "Z"})

    def test_entry_key_order_and_experimental(self):
        entry = ag.build_entry(None, "fake", SID, "Fake Game", {"channel": 1}, {"anticheat": "xigncode3"}, True)
        self.assertEqual(list(entry), ["id", "stove_id", "title", "brand", "experimental", "news", "install"])
        self.assertEqual(entry["brand"]["hero"], ["FAKE", "GAME"])
        old = {"id": "fake", "stove_id": SID, "title": "T", "brand": {"publisher": "P", "hero": ["T"]}, "extra": 1}
        self.assertEqual(ag.build_entry(old, "fake", SID, "T", {}, None, False)["extra"], 1)

    def test_dump_matches_prettier_style(self):
        text = ag.dump_json({"games": [{"id": "a", "hero": ["A", "B"], "o": {"k": 1}}]})
        self.assertIn('"hero": ["A", "B"]', text)
        self.assertIn('"o": { "k": 1 }', text)
        self.assertEqual(json.loads(text), {"games": [{"id": "a", "hero": ["A", "B"], "o": {"k": 1}}]})


class EndToEnd(unittest.TestCase):
    def test_run_offline(self):
        m = manifest(extra=[record(4, "/bin/xnina_x64.xem", chunk=4)])
        raw = json.dumps(m).encode()
        url = f"https://fake-dl.game.onstove.com/game/dpms_{SID}/{SID}_7.json"
        channel = {"channel_seq": 9, "default_lang": "en", "community_info": {
            "community_name": "Fake Game", "game_info": {"game_id": SID}}}
        board_list = {"list": [{"board_seq": 1, "board_name": "Announcements"}, {"board_seq": 2, "board_name": "Fanart"}]}
        posts = {1: [{"channel_seq": 9, "user_info": {"channel_grade_code": "official"}}],
                 2: [{"channel_seq": 9, "user_info": {"channel_grade_code": "grade_2"}}]}

        def fake_api(path):
            return channel if "/channel/fakecom/" in path else board_list

        def fake_get(u, limit, headers=None, timeout=30):
            return raw if u == url else SDK_PACKED

        with tempfile.TemporaryDirectory() as d:
            cat = Path(d) / "catalog.json"
            cat.write_text(json.dumps({"games": [{"id": "keep", "stove_id": "STOVE_K", "title": "K"}]}))
            args = ag.argparse.Namespace(target="fakecom/global", id=None, title=None, board=[], install=True,
                                         manifest_url=url, engine=None, folder=None, dry_run=False)
            with mock.patch.object(ag, "CATALOG", cat), mock.patch.object(ag, "api_json", fake_api), \
                    mock.patch.object(ag, "sample_board", lambda i: posts[i]), \
                    mock.patch.object(ag, "http_get", fake_get), mock.patch.object(ag.shutil, "which", lambda n: None):
                lines = []
                ag.run(args, lines.append)
            games = json.loads(cat.read_text())["games"]
        self.assertEqual([g["id"] for g in games], ["keep", "fake-game"])
        game = games[1]
        self.assertTrue(game["experimental"])
        self.assertEqual(game["news"]["boards"], [{"id": 1, "category": "announcements", "grades": ["official"]}])
        self.assertEqual(game["install"]["folder"], "FakeGame")
        self.assertEqual(game["install"]["cdn"], "fake-dl.game.onstove.com")
        self.assertTrue(any("Checklist" in l for l in lines))


if __name__ == "__main__":
    unittest.main()
