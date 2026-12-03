import en from "./locales/en.json" with { type: "json" };
import es from "./locales/es.json" with { type: "json" };

export type Locale = "en" | "es";
export type MessageKey = keyof typeof en;
export type Parameters = Record<string, string | number>;
export const catalogs = { en, es };
export const languageStorageKey = "ember.language";

export function detectLocale(languages: readonly string[]): Locale {
  for (const language of languages) {
    const base = language.toLowerCase().split(/[-_]/)[0];
    if (base === "en" || base === "es") return base;
  }
  return "en";
}
export function initialLocale(): Locale {
  try {
    const saved = localStorage.getItem(languageStorageKey);
    if (saved === "en" || saved === "es") return saved;
  } catch {
    /* Language still works when storage is unavailable. */
  }
  return detectLocale(
    typeof navigator === "undefined"
      ? []
      : navigator.languages?.length
        ? navigator.languages
        : [navigator.language],
  );
}
let locale = initialLocale();
const listeners = new Set<() => void>();
export const getLocale = () => locale;
export function subscribeLocale(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}
export function setLocale(next: Locale) {
  if (next !== "en" && next !== "es") return;
  try {
    localStorage.setItem(languageStorageKey, next);
  } catch {
    /* Memory preference remains usable. */
  }
  if (locale === next) return;
  locale = next;
  if (typeof document !== "undefined") document.documentElement.lang = next;
  listeners.forEach((listener) => listener());
}
if (typeof document !== "undefined") document.documentElement.lang = locale;

export function translate(
  key: MessageKey,
  params: Parameters = {},
  language: Locale = locale,
): string {
  const template = catalogs[language][key];
  // Values are never interpreted as HTML or recursively interpolated.
  return template.replace(/\{(\w+)\}/g, (placeholder, name: string) =>
    Object.hasOwn(params, name) ? String(params[name]) : placeholder,
  );
}
export const t = translate;

export type LocalizedMessage = { key: string; params?: Parameters };

// Engine messages are `{key, params}` objects naming a catalog entry. Anything
// the catalog does not know is reported as such instead of being rendered raw,
// so a stale or foreign key can never crash the UI or leak arbitrary text.
export function localize(
  message: LocalizedMessage | null | undefined,
  language: Locale = locale,
): string {
  if (!message || typeof message.key !== "string" || !message.key) return "";
  if (Object.hasOwn(catalogs[language], message.key))
    return translate(message.key as MessageKey, message.params ?? {}, language);
  return translate("errors.unknown", { key: message.key }, language);
}
// Enumerated engine identifiers (update actions, news categories) are
// translated under `<prefix>.<id>`; an unknown id is shown as-is.
export function labelFor(
  prefix: string,
  id: string,
  language: Locale = locale,
): string {
  const key = `${prefix}.${id}`;
  return Object.hasOwn(catalogs[language], key)
    ? translate(key as MessageKey, {}, language)
    : id;
}
export function formatNumber(value: number, digits = 0): string {
  return new Intl.NumberFormat(locale, {
    minimumFractionDigits: digits,
    maximumFractionDigits: digits,
  }).format(value);
}
