import catalog from "../games/catalog.json" with { type: "json" };

// The compiled-in game catalog (games/catalog.json) is the only source of
// per-game data. Install and launch details stay in the engine; the UI only
// needs presentation and news metadata.
type CatalogGame = (typeof catalog.games)[number];
export type Game = {
  id: string;
  title: string;
  artwork: string;
  publisher: string;
  hero: string[];
  tagline: Record<string, string>;
  // Absent for games without a news feed.
  newsLanguage: string | null;
  newsPage: string | null;
  // News category ids in catalog order, without duplicates.
  categories: string[];
};

function toGame(game: CatalogGame): Game {
  const news = "news" in game ? (game.news as CatalogGame["news"]) : undefined;
  return {
    id: game.id,
    title: game.title,
    artwork: game.brand.artwork,
    publisher: game.brand.publisher,
    hero: game.brand.hero,
    tagline: game.brand.tagline,
    newsLanguage: news?.language ?? null,
    newsPage: news?.page ?? null,
    categories: [...new Set(news?.boards.map((board) => board.category))],
  };
}
export const games: Game[] = catalog.games.map(toGame);
// Pages whose `<page><digits>` links the launcher may open.
export const newsPages: string[] = games.flatMap((game) =>
  game.newsPage ? [game.newsPage] : [],
);
