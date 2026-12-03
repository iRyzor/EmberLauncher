import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import ts from "typescript";

// The UI derives its game list from games/catalog.json and shares the news
// link allowlist with the desktop shell, so these tie the three together.
const catalog = JSON.parse(
  readFileSync(new URL("../games/catalog.json", import.meta.url), "utf8"),
);
const { games, newsPages } = await import("../src/games.ts");

// api.ts uses bundler-style imports, so compile the real file and point its
// imports at the real catalog module and a stub for the Tauri bridge.
const folder = mkdtempSync(join(tmpdir(), "ember-games-"));
const { isNewsLink } = await (async () => {
  const output = ts
    .transpileModule(
      readFileSync(new URL("../src/api.ts", import.meta.url), "utf8"),
      {
        compilerOptions: {
          target: ts.ScriptTarget.ES2022,
          module: ts.ModuleKind.ESNext,
        },
      },
    )
    .outputText.replace(
      '"@tauri-apps/api/core"',
      '"data:text/javascript,export const invoke=()=>{}"',
    )
    .replace(
      '"./games"',
      JSON.stringify(import.meta.resolve("../src/games.ts")),
    );
  const file = join(folder, "api.mjs");
  writeFileSync(file, output);
  try {
    return await import(pathToFileURL(file).href);
  } finally {
    rmSync(folder, { recursive: true, force: true });
  }
})();

test("games.ts mirrors the catalog in order", () => {
  assert.equal(games.length, catalog.games.length);
  catalog.games.forEach((entry: any, index: number) => {
    const game = games[index];
    assert.equal(game.id, entry.id);
    assert.equal(game.title, entry.title);
    assert.equal(game.publisher, entry.brand.publisher);
    assert.deepEqual(game.hero, entry.brand.hero);
    assert.equal(game.artwork, entry.brand.artwork ?? null);
    assert.deepEqual(game.tagline, entry.brand.tagline ?? null);
    assert.equal(game.newsPage, entry.news?.page ?? null);
    assert.equal(game.newsLanguage, entry.news?.language ?? null);
    assert.equal(game.experimental, entry.experimental === true);
    // A game that is not on the STOVE shield must be flagged experimental.
    if (entry.install && entry.install.anticheat !== "stove-shield")
      assert.ok(game.experimental, entry.id);
    assert.equal(game.anticheat === null, !entry.install);
    assert.deepEqual(game.categories, [
      ...new Set((entry.news?.boards ?? []).map((b: any) => b.category)),
    ]);
  });
  assert.equal(new Set(games.map((game) => game.id)).size, games.length);
});

test("every catalog news page passes the link check and nothing else does", () => {
  assert.deepEqual(
    newsPages,
    catalog.games.flatMap((g: any) => (g.news ? [g.news.page] : [])),
  );
  for (const page of newsPages) {
    assert.ok(isNewsLink(`${page}12345`), page);
    assert.ok(isNewsLink(`${page}${"9".repeat(20)}`), page);
    for (const bad of [
      page,
      `${page}${"9".repeat(21)}`,
      `${page}1a`,
      `${page}1?x=1`,
      `${page}1/`,
      `http://${page.slice("https://".length)}1`,
      `https://evil.example/?u=${page}1`,
    ])
      assert.ok(!isNewsLink(bad), bad);
  }
  assert.ok(!isNewsLink("https://page.onstove.com/other/en/view/1"));
});

test("branding strings are reachable for both locales", () => {
  for (const game of games)
    for (const locale of ["en", "es"])
      if (game.tagline)
        assert.ok(game.tagline[locale]?.trim(), `${game.id} ${locale}`);
});
