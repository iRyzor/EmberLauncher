import { invoke } from "@tauri-apps/api/core";
import { games, newsPages } from "./games";
// Engine messages are catalog keys plus parameters; the UI owns all wording.
export type Message = { key: string; params?: Record<string, string | number> };
export function isMessage(value: unknown): value is Message {
  return (
    typeof value === "object" &&
    value !== null &&
    typeof (value as { key?: unknown }).key === "string"
  );
}
// A failed engine call, already normalized to a catalog message.
export class ApiError extends Error {
  readonly info: Message;
  constructor(info: Message) {
    super(info.key);
    this.info = info;
  }
}
export function messageOf(error: unknown, fallback: string): Message {
  if (error instanceof ApiError) return error.info;
  if (isMessage(error)) return error;
  return { key: fallback };
}
// What the engine reports for one installable game (`Snapshot.games[id]`).
export type GameSnapshot = {
  version: number | null;
  // The installed STOVE SDK; an untested one only shows a notice.
  sdk?: { version: string | null; tested: boolean } | null;
  updates?: { published_version: number; update_available: boolean } | null;
  prepared: boolean;
  resumable_download?: { published_version: number } | null;
  recovery_needed?: boolean;
  prepared_summary?: {
    installed_version: number;
    published_version: number;
    change_count: number;
    download_bytes: number;
    changes: { path: string; action: string }[];
  } | null;
  game_directory?: string | null;
  game_installed: boolean;
  fresh_destination?: boolean;
  game_running?: boolean;
  game_starting?: boolean;
  launch_phase?: string | null;
  // Closing a game never uses the shared job slot.
  stop?: {
    kind: string;
    running: boolean;
    error?: Message | null;
    result?: { closed?: boolean; force_required?: boolean } | null;
  } | null;
  // Effective values, and the game's own override (null: the general default).
  runner: string;
  env: string;
  runner_override?: string | null;
  env_override?: string | null;
};
export type Job = {
  kind: string;
  // The game the job works on; null for account and prefix jobs.
  game_id?: string | null;
  running: boolean;
  detail?: Message;
  cancelling?: boolean;
  progress?: {
    phase: string;
    downloaded_bytes: number;
    total_bytes: number;
    bytes_per_second: number;
    eta_seconds?: number | null;
    package_index?: number;
    package_count?: number;
    path?: string;
  };
  error?: Message;
  result?: Record<string, unknown>;
};
export type Snapshot = {
  remember_session?: boolean;
  account_warning?: Message | null;
  phase: string;
  detail: Message;
  image?: string | null;
  connected: boolean;
  reauth_required?: boolean;
  // The single heavy job slot shared by every game.
  job?: Job;
  root: string;
  suggested_prefix?: string;
  platform?: string;
  native_game?: boolean;
  runtime_prefix?: string | null;
  // General defaults; each game can override them.
  runner: string;
  runners?: { name: string; path: string; kind: string }[];
  env?: string;
  // Every installable catalog game by id; news-only games are absent.
  games?: Record<string, GameSnapshot>;
  error?: Message;
};
async function rpc<T>(
  action: string,
  payload?: Record<string, unknown>,
): Promise<T> {
  if ("__TAURI_INTERNALS__" in window) {
    try {
      return await invoke("engine_request", { action, payload });
    } catch (error) {
      throw new ApiError(messageOf(error, "errors.engine.contactFailed"));
    }
  }
  const result = await fetch("/api", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ action, payload }),
  });
  if (!result.ok)
    throw new ApiError({ key: "errors.engine.launcherContactFailed" });
  return result.json();
}

export function request(
  action: string,
  payload?: Record<string, unknown>,
): Promise<Snapshot> {
  return rpc<Snapshot>(action, payload);
}
export type NewsItem = {
  id: number;
  title: string;
  summary: string;
  category: string;
  published_at: number;
  updated_at: number;
  image: string | null;
  url: string;
  content?: string;
};
export type NewsResponse = {
  news: {
    items?: NewsItem[];
    article?: NewsItem;
    fetched_at: number;
    partial?: boolean;
  } | null;
  loading: boolean;
  cached: boolean;
  error?: Message | null;
};
export function newsRequest(
  gameId: string,
  articleId?: number,
  refresh = false,
): Promise<NewsResponse> {
  return rpc<NewsResponse>("news", {
    game_id: gameId,
    refresh,
    ...(articleId ? { article_id: articleId } : {}),
  });
}
// A news link is `<catalog news page><digits>`; nothing else may be opened.
export function isNewsLink(url: string): boolean {
  return newsPages.some(
    (page) => url.startsWith(page) && /^\d{1,20}$/.test(url.slice(page.length)),
  );
}
export async function openNewsOriginal(url: string) {
  if (!isNewsLink(url))
    throw new ApiError({ key: "errors.news.linkNotAllowed" });
  if ("__TAURI_INTERNALS__" in window) return invoke("open_news_link", { url });
  window.open(url, "_blank", "noopener,noreferrer");
}

export async function openCreatorProfile() {
  if ("__TAURI_INTERNALS__" in window) return invoke("open_creator_profile");
  window.open("https://github.com/iRyzor", "_blank", "noopener,noreferrer");
}

// Opens the game's Terms of Use page. The UI only names the game; the URL comes
// from the compiled-in catalog (and is validated again by the desktop shell).
export async function openTerms(gameId: string) {
  const url = games.find((game) => game.id === gameId)?.termsUrl;
  if (!url) throw new ApiError({ key: "errors.games.termsUnavailable" });
  if ("__TAURI_INTERNALS__" in window) return invoke("open_terms", { gameId });
  window.open(url, "_blank", "noopener,noreferrer");
}
