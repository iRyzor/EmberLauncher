"""Tie every catalog key the engine can emit to the locale catalogs."""
import json
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[1]
LOCALES = ROOT / "locales"
ENGINE = ROOT / "engine/rust/src"
DESKTOP = ROOT / "desktop/src"

KEY_SHAPE = re.compile(r"[a-z][a-zA-Z0-9]*(\.[a-zA-Z0-9]+)+")
# Enumerated ids are translated by prefix (`labelFor`).
PREFIXED = ("news.category.", "updates.action.")
# Each emitting helper, with the index of the argument that carries the key.
EMITTERS = [
    (re.compile(rf"\b{name}\s*\(", re.ASCII), index)
    for name, index in (("Error::new", 0), ("Error::with", 0), ("msg", 0),
                        ("msg_with", 0), ("fail", 0), ("require", 1))
]


def string_literals(source):
    """Contents of the plain string literals in Rust source (raw strings are skipped)."""
    found = []
    i, n = 0, len(source)
    while i < n:
        if source.startswith("//", i):
            end = source.find("\n", i)
            i = n if end == -1 else end
            continue
        if source.startswith("/*", i):
            depth = 1
            i += 2
            while i < n and depth:
                if source.startswith("/*", i):
                    depth += 1
                    i += 2
                elif source.startswith("*/", i):
                    depth -= 1
                    i += 2
                else:
                    i += 1
            continue
        raw = re.compile(r'(?:r|[bc]r)(#*)"').match(source, i)
        if raw:
            terminator = '"' + raw[1]
            end = source.find(terminator, raw.end())
            i = n if end == -1 else end + len(terminator)
            continue
        if source[i] == '"':
            j = i + 1
            while j < n and source[j] != '"':
                j += 2 if source[j] == "\\" else 1
            found.append(source[i + 1:j])
            i = j + 1
            continue
        if source[i] == "'":
            if source[i + 1:i + 2] == "\\" or source[i + 2:i + 3] == "'":
                j = i + 1
                while j < n:
                    if source[j] == "\\":
                        j += 2
                        continue
                    j += 1
                    if source[j - 1] == "'":
                        break
                i = j
            else:  # lifetimes like 'static
                i = re.compile(r"[A-Za-z0-9_]*").match(source, i + 1).end()
            continue
        i += 1
    return found


def arguments_of(text, opening):
    """Arguments of the call whose open paren is at `opening`."""
    args = []
    depth = 0
    start = i = opening
    start += 1
    while i < len(text):
        c = text[i]
        if c == '"':
            i += 1
            while i < len(text) and text[i] != '"':
                i += 2 if text[i] == "\\" else 1
        elif c == "'" and (text[i + 1:i + 2] == "\\" or text[i + 2:i + 3] == "'"):
            i += 3 if text[i + 1] == "\\" else 2
        elif c in "([{":
            depth += 1
        elif c in ")]}":
            depth -= 1
            if depth == 0:
                args.append(text[start:i].strip())
                break
        elif c == "," and depth == 1:
            args.append(text[start:i].strip())
            start = i + 1
        i += 1
    return args


def emitted_keys(text):
    keys = []
    for pattern, index in EMITTERS:
        for match in pattern.finditer(text):
            # Skip function definitions such as `pub fn require(condition: bool, key: &str)`.
            if re.search(r"\bfn\s+\Z", text[max(0, match.start() - 4):match.start()], re.ASCII):
                continue
            args = arguments_of(text, match.end() - 1)
            if index < len(args):
                literal = re.fullmatch(r'"((?:[^"\\]|\\.)*)"', args[index])
                if literal:
                    keys.append(literal[1])
    keys += re.findall(r'"key"\s*:\s*"([^"]+)"', text)
    # Keys declared in tables and constants rather than at the call site.
    keys += [value for value in string_literals(text)
             if re.fullmatch(r"(errors|warnings|state)\.[A-Za-z0-9.]+", value)]
    return keys


def read(path):
    return path.read_text(encoding="utf-8")


class EngineMessages(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.en = json.loads(read(LOCALES / "en.json"))
        cls.es = json.loads(read(LOCALES / "es.json"))
        cls.sources = {path.name: read(path) for path in sorted(ENGINE.glob("*.rs"))
                       if path.name != "tests.rs"}

    def test_catalogs_share_keys_values_and_parameters(self):
        self.assertEqual(sorted(self.en), sorted(self.es))
        for key in self.es:
            self.assertRegex(key, rf"\A{KEY_SHAPE.pattern}\Z")
            self.assertTrue(self.en[key].strip(), f"en: {key}")
            self.assertTrue(self.es[key].strip(), f"es: {key}")
            parameters = [sorted(re.findall(r"\{(\w+)\}", catalog[key], re.ASCII))
                          for catalog in (self.en, self.es)]
            self.assertEqual(*parameters, key)

    def test_every_emitted_key_exists_in_the_catalog(self):
        checked = 0
        for name, text in self.sources.items():
            for key in emitted_keys(text):
                self.assertIn(key, self.en, f"{name}: unknown message key")
                checked += 1
        self.assertGreater(checked, 300, "too few keys found; scanner is broken")

    def test_engine_never_passes_display_prose_as_a_key(self):
        for name, text in self.sources.items():
            for key in emitted_keys(text):
                self.assertTrue(KEY_SHAPE.fullmatch(key), f'{name}: "{key}" is not a catalog key')
            for value in string_literals(text):
                self.assertIsNone(re.search("[áéíóúñ¿¡]", value),
                                  f"{name}: Spanish text in engine source: {value}")

    def test_stove_code_mapping_only_references_catalog_keys(self):
        mapped = re.findall(r'"(errors\.stove\.[A-Za-z]+)"', self.sources["auth.rs"])
        self.assertGreaterEqual(len(mapped), 28)
        for key in mapped:
            self.assertIn(key, self.en)

    def test_every_catalog_key_is_referenced_by_the_ui_or_engine(self):
        desktop = [read(path) for path in sorted(DESKTOP.rglob("*.rs"))]
        used = "\n".join([*self.sources.values(), *desktop])
        unused = [key for key in self.en
                  if not key.startswith(PREFIXED) and f'"{key}"' not in used]
        self.assertTrue(not unused, f"unused catalog keys: {' '.join(unused)}")

    def test_tokenizer_handles_rust_syntax(self):
        source = r'''
            let a = r"\\?\"; let b = br#"say "raw""#;
            fn f<'a>(x: &'a str) -> &'static str { "one" }
            let q = '"'; let e = '\''; // "line comment"
            /* outer /* "nested" */ "still comment" */
            let c = "two \" quoted";
        '''
        self.assertEqual(string_literals(source), ["one", r"two \" quoted"])


if __name__ == "__main__":
    unittest.main()
