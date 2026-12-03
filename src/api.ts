import { invoke } from "@tauri-apps/api/core";
import { newsPages } from "./games";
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
export type Snapshot = {
  remember_session?: boolean;
  account_warning?: Message | null;
  phase: string;
  detail: Message;
  image?: string | null;
  connected: boolean;
  reauth_required?: boolean;
  version: number | null;
  updates?: { published_version: number; update_available: boolean };
  job?: {
    kind: string;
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
  prepared: boolean;
  resumable_download?: { published_version: number } | null;
  game_running?: boolean;
  game_starting?: boolean;
  recovery_needed?: boolean;
  prepared_summary?: {
    installed_version: number;
    published_version: number;
    change_count: number;
    download_bytes: number;
    changes: { path: string; action: string }[];
  } | null;
  root: string;
  game_directory?: string | null;
  suggested_prefix?: string;
  platform?: string;
  native_game?: boolean;
  runtime_prefix?: string | null;
  runner: string;
  runners?: { name: string; path: string; kind: string }[];
  env?: string;
  game_installed: boolean;
  fresh_destination?: boolean;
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
