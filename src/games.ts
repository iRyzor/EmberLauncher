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
