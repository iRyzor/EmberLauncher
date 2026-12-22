import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { stringLiterals } from "./rust_source.ts";

// The engine speaks in catalog keys. These checks tie every key the Rust code
// can emit to en.json so a typo becomes a failing test instead of a runtime
// "unexpected message" in the UI.
const en: Record<string, string> = JSON.parse(
  readFileSync(new URL("../src/locales/en.json", import.meta.url), "utf8"),
);
const folders = [
  new URL("../engine/rust/src/", import.meta.url),
  new URL("../src-tauri/src/", import.meta.url),
];
const sources = folders.flatMap((folder) =>
  readdirSync(folder)
    .filter((file) => file.endsWith(".rs") && file !== "tests.rs")
    .map((file) => ({
      file: folder.pathname.split("/").slice(-3, -1).join("/") + "/" + file,
      text: readFileSync(new URL(file, folder), "utf8"),
    })),
);

// Index of the matching close paren, skipping string and char literals.
function argumentsOf(text: string, open: number): string[] {
  const args: string[] = [];
  let depth = 0;
  let start = open + 1;
  for (let i = open; i < text.length; i++) {
    const c = text[i];
    if (c === '"') {
      i++;
      while (i < text.length && text[i] !== '"') i += text[i] === "\\" ? 2 : 1;
    } else if (c === "'" && (text[i + 1] === "\\" || text[i + 2] === "'")) {
      i += text[i + 1] === "\\" ? 3 : 2;
    } else if ("([{".includes(c)) depth++;
    else if (")]}".includes(c)) {
      depth--;
      if (depth === 0) {
        args.push(text.slice(start, i).trim());
        return args;
      }
    } else if (c === "," && depth === 1) {
      args.push(text.slice(start, i).trim());
      start = i + 1;
    }
  }
  return args;
}
const literal = (argument: string | undefined) =>
  argument?.match(/^"((?:[^"\\]|\\.)*)"$/)?.[1];

// Which argument carries the key for each emitting helper.
const emitters: [RegExp, (args: string[]) => string | undefined][] = [
  [/\bError::new\s*\(/g, (a) => a[0]],
  [/\bError::with\s*\(/g, (a) => a[0]],
  [/\bmsg\s*\(/g, (a) => a[0]],
  [/\bmsg_with\s*\(/g, (a) => a[0]],
  [/\bfail\s*\(/g, (a) => a[0]],
  [/\brequire\s*\(/g, (a) => a[1]],
];
function emittedKeys(text: string): string[] {
  const keys: string[] = [];
  for (const [pattern, pick] of emitters) {
    for (const match of text.matchAll(pattern)) {
      // Skip function definitions such as `pub fn require(condition: bool, key: &str)`.
      if (
        /\bfn\s+$/.test(text.slice(Math.max(0, match.index! - 4), match.index))
      )
        continue;
      const open = match.index! + match[0].length - 1;
      const value = literal(pick(argumentsOf(text, open)));
      if (value !== undefined) keys.push(value);
    }
  }
  for (const match of text.matchAll(/"key"\s*:\s*"([^"]+)"/g))
    keys.push(match[1]);
  // Keys declared in tables and constants rather than at the call site.
  for (const value of stringLiterals(text))
    if (/^(errors|warnings|state)\.[A-Za-z0-9.]+$/.test(value))
      keys.push(value);
  return keys;
}

test("every key the engine can emit exists in the catalog", () => {
  let checked = 0;
  for (const { file, text } of sources) {
    for (const key of emittedKeys(text)) {
      assert.ok(
        Object.hasOwn(en, key),
        `${file}: unknown message key "${key}"`,
      );
      checked++;
    }
  }
  assert.ok(checked > 300, `only ${checked} keys found; scanner is broken`);
});

test("the engine never passes display prose where a key belongs", () => {
  for (const { file, text } of sources) {
    for (const key of emittedKeys(text))
      assert.match(
        key,
        /^[a-z][a-zA-Z0-9]*(\.[a-zA-Z0-9]+)+$/,
        `${file}: "${key}" is not a catalog key`,
      );
    for (const value of stringLiterals(text))
      assert.doesNotMatch(
        value,
        /[áéíóúñ¿¡]/,
        `${file}: Spanish text in engine source: ${value}`,
      );
  }
});

test("STOVE code mapping only references catalog keys", () => {
  const auth = sources.find((s) => s.file.endsWith("rust/src/auth.rs"))!;
  const mapped = [...auth.text.matchAll(/"(errors\.stove\.[A-Za-z]+)"/g)].map(
    (m) => m[1],
  );
  assert.ok(mapped.length >= 28);
  for (const key of mapped) assert.ok(Object.hasOwn(en, key), key);
});

test("every catalog key is referenced by the UI or the engine", () => {
  const read = (folder: URL, extension: RegExp) =>
    readdirSync(folder)
      .filter((file) => extension.test(file))
      .map((file) => readFileSync(new URL(file, folder), "utf8"))
      .join("\n");
  const native = ["", "model/", "shell/", "views/"].map((folder) =>
    read(new URL(`../desktop/src/${folder}`, import.meta.url), /\.rs$/),
  );
  const used =
    sources.map((s) => s.text).join("\n") +
    read(new URL("../src/", import.meta.url), /\.tsx?$/) +
    native.join("\n");
  for (const key of Object.keys(en)) {
    // Enumerated ids are translated by prefix (`labelFor`).
    if (/^(news\.category|updates\.action)\./.test(key)) continue;
    assert.ok(used.includes(`"${key}"`), `unused catalog key: ${key}`);
  }
});
