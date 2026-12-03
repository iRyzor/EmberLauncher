import catalog from "../games/catalog.json" with { type: "json" };

// The compiled-in game catalog (games/catalog.json) is the only source of
// per-game data. Install and launch details stay in the engine; the UI only
// needs presentation and news metadata.
type CatalogGame = (typeof catalog.games)[number];
export type Game = {
  id: string;
  title: string;
  // Absent when the catalog has no key art for the game.
  artwork: string | null;
  publisher: string;
  hero: string[];
  tagline: Record<string, string> | null;
  // Absent for games without a news feed.
  newsLanguage: string | null;
  newsPage: string | null;
  // Where the user accepts the game's Terms of Use; null when the catalog has none.
  termsUrl: string | null;
  // News category ids in catalog order, without duplicates.
  categories: string[];
  // Untested on Linux: install and launch ask for confirmation first.
  experimental: boolean;
  // Display name of the game's anti-cheat; null for news-only games.
  anticheat: string | null;
};

// Product names, not translated.
const anticheatNames: Record<string, string> = {
  "stove-shield": "STOVE Shield",
  xigncode3: "XIGNCODE3",
};

// A terms page is `https://policy.onstove.com?...&game_id=<stove id>`, the same
// rule the engine and the desktop shell enforce.
export function isTermsUrl(url: string, stoveId: string): boolean {
  const query = /^https:\/\/policy\.onstove\.com\/?\?([A-Za-z0-9_.=&-]*)$/.exec(
    url,
  )?.[1];
  if (query === undefined) return false;
  const ids = query
    .split("&")
    .filter((part) => part.startsWith("game_id="))
    .map((part) => part.slice("game_id=".length));
  return ids.length === 1 && ids[0] === stoveId;
}

function toGame(game: CatalogGame): Game {
  const news = "news" in game ? (game.news as CatalogGame["news"]) : undefined;
  const install =
    "install" in game ? (game.install as { anticheat: string }) : undefined;
  return {
    id: game.id,
    title: game.title,
    artwork: game.brand.artwork ?? null,
    publisher: game.brand.publisher,
    hero: game.brand.hero,
    tagline: game.brand.tagline ?? null,
    newsLanguage: news?.language ?? null,
    newsPage: news?.page ?? null,
    termsUrl:
      "terms_url" in game &&
      typeof game.terms_url === "string" &&
      isTermsUrl(game.terms_url, game.stove_id)
        ? game.terms_url
        : null,
    categories: [...new Set(news?.boards.map((board) => board.category))],
    experimental: "experimental" in game && game.experimental === true,
    anticheat: install
      ? (anticheatNames[install.anticheat] ?? install.anticheat)
      : null,
  };
}
export const games: Game[] = catalog.games.map(toGame);
// Pages whose `<page><digits>` links the launcher may open.
export const newsPages: string[] = games.flatMap((game) =>
  game.newsPage ? [game.newsPage] : [],
);
