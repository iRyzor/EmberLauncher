import { test } from "node:test";
import assert from "node:assert/strict";
import { JSDOM } from "jsdom";
const dom = new JSDOM("<!doctype html><html lang='en'><body></body></html>", {
  url: "http://localhost",
});
Object.assign(globalThis, {
  document: dom.window.document,
  localStorage: dom.window.localStorage,
});
const i18n = await import("../src/i18n.ts");
const {
  catalogs,
  translate,
  localize,
  labelFor,
  setLocale,
  getLocale,
  initialLocale,
  detectLocale,
} = i18n;
const placeholders = (text: string) =>
  [...text.matchAll(/\{(\w+)\}/g)].map((match) => match[1]).sort();

const KEY_SHAPE = /^[a-z][a-zA-Z0-9]*(\.[a-zA-Z0-9]+)+$/;
test("catalogs share semantic keys, non-empty values and interpolation parameters", () => {
  assert.deepEqual(
    Object.keys(catalogs.en).sort(),
    Object.keys(catalogs.es).sort(),
  );
  for (const key of Object.keys(catalogs.es) as (keyof typeof catalogs.es)[]) {
    assert.match(key, KEY_SHAPE);
    assert.ok(catalogs.en[key].trim(), `en: ${key}`);
    assert.ok(catalogs.es[key].trim(), `es: ${key}`);
    assert.deepEqual(
      placeholders(catalogs.en[key]),
      placeholders(catalogs.es[key]),
      key,
    );
  }
});
test("system languages support regional variants, priority and English fallback", () => {
  assert.equal(detectLocale(["es-DO", "en-US"]), "es");
  assert.equal(detectLocale(["en-GB", "es"]), "en");
  assert.equal(detectLocale(["de", "es_MX"]), "es");
  assert.equal(detectLocale(["ja-JP"]), "en");
  assert.equal(detectLocale([]), "en");
});
test("saved preference overrides detection; switching updates document language and subscribers", () => {
  let updates = 0;
  const stop = i18n.subscribeLocale(() => updates++);
  setLocale("es");
  assert.equal(document.documentElement.lang, "es");
  assert.equal(initialLocale(), "es");
  assert.equal(translate("nav.library"), "Biblioteca");
  setLocale("en");
  assert.equal(getLocale(), "en");
  assert.equal(document.documentElement.lang, "en");
  assert.equal(initialLocale(), "en");
  assert.equal(translate("nav.library"), "Library");
  assert.ok(updates >= 1);
  stop();
  localStorage.setItem(i18n.languageStorageKey, "unsupported");
  assert.notEqual(initialLocale(), "unsupported");
});
test("language changes remain usable when preference storage is blocked", () => {
  const storage = globalThis.localStorage;
  Object.defineProperty(globalThis, "localStorage", {
    configurable: true,
    get() {
      throw new Error("Storage blocked");
    },
  });
  try {
    setLocale("es");
    assert.equal(getLocale(), "es");
    assert.equal(document.documentElement.lang, "es");
    assert.ok(["en", "es"].includes(initialLocale()));
    setLocale("en");
  } finally {
    Object.defineProperty(globalThis, "localStorage", {
      configurable: true,
      value: storage,
      writable: true,
    });
  }
});
test("interpolation is literal and keeps file paths and diagnostic codes intact", () => {
  const path = "C:\\Games\\{count}\\$&\\game.exe";
  assert.equal(
    translate("updates.packageProgress", { index: 1, count: 2, path }, "en"),
    `Package 1 of 2 · ${path}`,
  );
});
test("localize renders engine messages by key and parameters", () => {
  assert.equal(
    localize({ key: "errors.stove.rejected", params: { code: -10001 } }, "en"),
    "STOVE rejected the operation (code -10001).",
  );
  assert.equal(
    localize(
      {
        key: "errors.stove.maintenanceUntil",
        params: { end: "2026-11-11 06:00" },
      },
      "en",
    ),
    "The game is under maintenance on STOVE until 2026-11-11 06:00 UTC.",
  );
  assert.equal(
    localize({ key: "errors.stove.http", params: { status: 401 } }, "en"),
    "STOVE returned HTTP 401.",
  );
  assert.equal(
    localize(
      {
        key: "runtime.webview2DownloadingProgress",
        params: { downloaded: "4", total: "8" },
      },
      "en",
    ),
    "Downloading WebView2 from Microsoft: 4 / 8 MiB.",
  );
  assert.equal(
    localize({ key: "errors.engine.operationInProgress" }, "en"),
    "Another operation is in progress.",
  );
  assert.equal(
    localize({ key: "errors.engine.operationInProgress" }, "es"),
    "Hay otra operación en curso.",
  );
  assert.equal(localize(null), "");
  assert.equal(localize(undefined), "");
});
test("unknown or hostile keys degrade to a generic message without crashing", () => {
  assert.equal(
    localize({ key: "errors.doesNotExist" }, "en"),
    "Unexpected message (errors.doesNotExist).",
  );
  assert.equal(
    localize({ key: "errors.doesNotExist" }, "es"),
    "Mensaje inesperado (errors.doesNotExist).",
  );
  for (const key of ["__proto__", "constructor", "toString", ""]) {
    assert.doesNotThrow(() => localize({ key }, "en"));
  }
  // Prose from an older engine is reported as an unknown key, never as a translation.
  assert.equal(
    localize({ key: "Hay otra operación en curso." }, "en"),
    "Unexpected message (Hay otra operación en curso.).",
  );
  assert.doesNotThrow(() => localize({ key: 5 } as never, "en"));
});
test("enumerated engine identifiers are translated by prefix", () => {
  assert.equal(labelFor("updates.action", "delete", "en"), "remove");
  assert.equal(labelFor("updates.action", "replace", "es"), "reemplazar");
  assert.equal(labelFor("news.category", "teamNotes", "en"), "Team notes");
  assert.equal(labelFor("news.category", "unheard-of", "en"), "unheard-of");
});
