import packageMetadata from "../package.json" with { type: "json" };
import { t, localize, labelFor, setLocale, formatNumber } from "./i18n";
import { useLocale } from "./useLocale";
import React, { useState, useEffect, useRef } from "react";
import { createRoot } from "react-dom/client";
import {
  Flame,
  LayoutGrid,
  Download,
  Settings,
  ChevronRight,
  ArrowUpRight,
  Play,
  Square,
  ShieldCheck,
  Folder,
  RefreshCw,
  X,
  Check,
  LogOut,
  Monitor,
  Terminal,
  ScanLine,
  LoaderCircle,
  ArrowLeft,
  HardDrive,
  CheckCircle2,
  AlertCircle,
  Trash2,
  TriangleAlert,
} from "lucide-react";
import {
  request,
  openCreatorProfile,
  openTerms,
  messageOf,
  type Message,
  type Snapshot,
  type GameSnapshot,
} from "./api";
import { getVersion } from "@tauri-apps/api/app";
import "./style.css";
import { games, type Game } from "./games";
import { NewsPanel } from "./NewsPanel";

// The accept-terms error offers the game's terms page and a retry, but only for
// a catalog game that has a terms page.
function TermsActions({
  error,
  onRetry,
  onFail,
}: {
  error: Message | null | undefined;
  onRetry: () => void;
  onFail: (error: Message) => void;
}) {
  const gameId = error?.params?.game_id;
  if (error?.key !== "errors.stove.termsRequired" || typeof gameId !== "string")
    return null;
  if (!games.find((game) => game.id === gameId)?.termsUrl) return null;
  return (
    <div className="terms-actions">
      <button
        className="outline"
        onClick={() =>
          void openTerms(gameId).catch((e) =>
            onFail(messageOf(e, "errors.browser.openFailed")),
          )
        }
      >
        {t("terms.accept")}
      </button>
      <button className="outline" onClick={onRetry}>
        {t("terms.retry")}
      </button>
    </div>
  );
}

// The game's key art feeds the `--game-art` custom property used by style.css;
// games without artwork fall back to a neutral dark gradient.
const artStyle = (game: Game) =>
  ({
    "--game-art": game.artwork
      ? `url("${game.artwork}")`
      : "linear-gradient(135deg, #2a2d36, #16171b)",
  }) as React.CSSProperties;
const initial: Snapshot = {
  phase: "loading",
  detail: { key: "state.connectingToLauncher" },
  connected: false,
  root: "",
  runner: "wine",
  games: {},
};
// Stands in for a game the engine does not manage (news-only, or not loaded yet).
const noGame: GameSnapshot = {
  version: null,
  prepared: false,
  game_installed: false,
  runner: "wine",
  env: "",
};
function bytes(value: number) {
  if (value >= 1024 ** 3) return `${formatNumber(value / 1024 ** 3, 2)} GB`;
  if (value >= 1024 ** 2) return `${formatNumber(value / 1024 ** 2, 1)} MB`;
  return `${formatNumber(value / 1024, 1)} KB`;
}
function RunnerPicker({
  state,
  runner,
  setRunner,
}: {
  state: Snapshot;
  runner: string;
  setRunner: (runner: string) => void;
}) {
  useLocale();
  if (state.native_game || !state.runners?.length) return null;
  return (
    <label>
      {t("settings.wineVersion")}
      <select
        className="runner-select"
        value={state.runners.some((p) => p.path === runner) ? runner : ""}
        onChange={(e) => e.target.value && setRunner(e.target.value)}
      >
        <option value="">{t("common.select")}</option>
        {state.runners.map((p) => (
          <option key={p.path} value={p.path}>
            {p.kind === "proton" ? `Proton · ${p.name}` : `Wine · ${p.name}`}
          </option>
        ))}
      </select>
    </label>
  );
}
// Chooses which installable game the updates and settings pages act on.
function GamePicker({
  games,
  value,
  onChange,
}: {
  games: Game[];
  value: string;
  onChange: (id: string) => void;
}) {
  useLocale();
  return (
    <label className="game-picker">
      {t("library.gamesHeading")}
      <select
        className="runner-select"
        value={value}
        onChange={(e) => onChange(e.target.value)}
      >
        {games.map((game) => (
          <option key={game.id} value={game.id}>
            {game.title}
          </option>
        ))}
      </select>
    </label>
  );
}
function App() {
  const locale = useLocale();
  const [launcherVersion, setLauncherVersion] = useState(
    packageMetadata.version,
  );
  const [state, setState] = useState(initial),
    [page, setPage] = useState("library"),
    [selectedGame, setSelectedGame] = useState<Game | null>(null),
    [pickedId, setPickedId] = useState<string | null>(null),
    [modal, setModal] = useState(false),
    [setup, setSetup] = useState(false),
    [advanced, setAdvanced] = useState(false),
    [busy, setBusy] = useState(false),
    [error, setError] = useState<Message | null>(null),
    [toast, setToast] = useState<Message | null>(null),
    [root, setRoot] = useState(""),
    [prefix, setPrefix] = useState(""),
    [env, setEnv] = useState(""),
    [runner, setRunner] = useState("wine"),
    [gameRunner, setGameRunner] = useState(""),
    [gameEnv, setGameEnv] = useState(""),
    [gameEnvDefault, setGameEnvDefault] = useState(true),
    [newRoot, setNewRoot] = useState(""),
    [newPrefix, setNewPrefix] = useState(""),
    [uninstallTarget, setUninstallTarget] = useState<string | null>(null),
    // An experimental game waiting for the user's confirmation, with the
    // request to send once it is given.
    [experimentalAsk, setExperimentalAsk] = useState<{
      game: Game;
      run: () => void;
    } | null>(null);
  const dialogRef = useRef<HTMLElement>(null);
  const askRef = useRef<HTMLElement>(null);
  // Experimental games confirmed during this session.
  const acceptedExperimental = useRef(new Set<string>());
  const setupRequested = useRef(false);
  const restoreChecked = useRef(false);
  const inflight = useRef(false);
  const polling = useRef(false);
  const revision = useRef(0);
  const observe = async (action: "state" | "poll") => {
    if (polling.current || inflight.current) return;
    polling.current = true;
    const started = revision.current;
    try {
      const snapshot = await request(action);
      if (!inflight.current && revision.current === started) {
        setState(snapshot);
        if (snapshot.error) setError(snapshot.error);
      }
    } catch (e) {
      if (!inflight.current && revision.current === started) {
        setError(
          (current) =>
            current || messageOf(e, "errors.engine.contactLauncherFailed"),
        );
      }
    } finally {
      polling.current = false;
    }
  };
  // The last action sent, so a failure that needs the user to act elsewhere
  // (accepting terms) can be retried once they are done.
  const lastCall = useRef<{
    action: string;
    payload?: Record<string, unknown>;
  } | null>(null);
  const call = async (action: string, payload?: Record<string, unknown>) => {
    if (inflight.current) return;
    inflight.current = true;
    lastCall.current = { action, payload };
    revision.current += 1;
    setBusy(true);
    setError(null);
    try {
      const s = await request(action, payload);
      setState(s);
      if (s.error) {
        setError(s.error);
        if (action === "bootstrap") setupRequested.current = false;
      }
      if (["settings", "new_installation"].includes(action) && !s.error)
        setToast({ key: "settings.saved" });
      if (action === "new_installation" && !s.error) setPage("downloads");
    } catch (e) {
      if (action === "bootstrap") setupRequested.current = false;
      setError(messageOf(e, "errors.engine.operationFailed"));
    } finally {
      inflight.current = false;
      setBusy(false);
    }
  };
  // Games the engine installs; news-only catalog games are not in `state.games`.
  const installable = games.filter((g) => state.games?.[g.id]);
  // The game that installs, updates and settings act on: the one open in the
  // library, else the one picked on those pages, else the first.
  const focus: Game | undefined =
    (selectedGame && state.games?.[selectedGame.id]
      ? selectedGame
      : installable.find((g) => g.id === pickedId)) ?? installable[0];
  const gs: GameSnapshot = (focus && state.games?.[focus.id]) || noGame;
  const gameStates = Object.values(state.games ?? {});
  const anyRunning = gameStates.some((g) => g.game_running || g.game_starting);
  const running = !!gs.game_running || !!gs.game_starting;
  const operation = busy || !!state.job?.running;
  // One heavy job runs at a time. It blocks a game only when it works on that game
  // (or on no game, like preparing a prefix); other games can still start and stop.
  const jobHere = !state.job?.game_id || state.job.game_id === focus?.id;
  const jobGame = games.find((g) => g.id === state.job?.game_id);
  const sessionJob =
    !!state.job?.running &&
    ["restore_account", "renew_session", "check_updates", "prepare"].includes(
      state.job.kind,
    );
  const launchBlocked =
    busy || (!!state.job?.running && (jobHere || sessionJob));
  const panelJob = jobHere ? state.job : undefined;
  const jobOf = (kind: string) =>
    state.job?.kind === kind && jobHere ? state.job : undefined;
  const depJob = jobOf("prepare_dependencies");
  const uninstallJob = jobOf("uninstall");
  const restoring =
    !!state.job?.running && state.job.kind === "restore_account";
  const stopping = !!gs.stop?.running;
  const anyStopping = gameStates.some((g) => g.stop?.running);
  const version = gs.version === null ? "—" : String(gs.version);
  const status = restoring
    ? t("auth.restoringSession")
    : anyStopping
      ? t("library.closingGame")
      : anyRunning
        ? t("library.gameRunning")
        : state.job?.running && jobGame
          ? t("library.jobOnGame", { game: jobGame.title })
          : state.connected
            ? t("account.connectedStatus")
            : t("account.noAccountConnection");
  // A short installed/running/busy note for a game, shown in the sidebar and library.
  const gameNote = (game: Game) => {
    const g = state.games?.[game.id];
    if (!g) return t("library.newsOnlyBadge");
    if (g.stop?.running) return t("library.closingGame");
    if (g.game_running || g.game_starting) return t("library.gameRunning");
    if (state.job?.running && state.job.game_id === game.id)
      return t("updates.operationInProgress");
    return g.game_installed
      ? t("library.installed")
      : t("library.availableToInstall");
  };
  // Game-scoped actions always say which game they are for.
  // Starting an install or a launch of an experimental game needs a
  // confirmation once per session; the engine refuses it without one.
  const callGame = (action: string, extra?: Record<string, unknown>) => {
    if (!focus) return Promise.resolve();
    if (
      focus.experimental &&
      ["launch", "bootstrap", "new_installation", "prepare"].includes(action)
    ) {
      const game = focus;
      const send = () =>
        call(action, { game_id: game.id, accept_experimental: true, ...extra });
      if (acceptedExperimental.current.has(game.id)) return send();
      setExperimentalAsk({
        game,
        run: () => {
          acceptedExperimental.current.add(game.id);
          void send();
        },
      });
      return Promise.resolve();
    }
    return call(action, { game_id: focus.id, ...extra });
  };
  useEffect(() => {
    setGameRunner(gs.runner_override ?? "");
    setGameEnv(gs.env_override ?? gs.env);
    setGameEnvDefault(gs.env_override == null);
  }, [focus?.id, gs.runner_override, gs.env_override]);
  useEffect(() => {
    void observe("state");
    const id = setInterval(() => {
      void observe("poll");
    }, 1000);
    return () => clearInterval(id);
  }, []);
  useEffect(() => {
    // The installed app version comes from tauri.conf.json, not package.json,
    // so the footer and about card never drift from the actual build.
    getVersion()
      .then(setLauncherVersion)
      .catch(() => {});
  }, []);
  useEffect(() => {
    if (state.phase === "loading" || restoreChecked.current) return;
    restoreChecked.current = true;
    if (state.remember_session && !state.connected)
      void call("restore_session");
  }, [state.phase]);
  useEffect(() => {
    if (state.root) {
      setRoot(state.root);
      setRunner(state.runner);
    }
  }, [state.root, state.runner]);
  useEffect(() => {
    setPrefix(state.runtime_prefix ?? "");
  }, [state.runtime_prefix]);
  useEffect(() => {
    setEnv(state.env ?? "");
  }, [state.env]);
  useEffect(() => {
    if (state.suggested_prefix)
      setNewPrefix((current) => current || state.suggested_prefix!);
  }, [state.suggested_prefix]);
  useEffect(() => {
    if (state.connected) setModal(false);
  }, [state.connected]);
  useEffect(() => {
    if (toast) {
      const id = setTimeout(() => setToast(null), 3500);
      return () => clearTimeout(id);
    }
  }, [toast]);
  useEffect(() => {
    if (!modal && !setup && !experimentalAsk) return;
    const previous = document.activeElement as HTMLElement | null;
    const dialog = (experimentalAsk ? askRef : dialogRef).current;
    const focusable = () =>
      Array.from(
        dialog?.querySelectorAll<HTMLElement>(
          'button:not(:disabled), input:not(:disabled), select:not(:disabled), summary, [tabindex="0"]',
        ) || [],
      ).filter((element) => element.getClientRects().length > 0);
    focusable()[0]?.focus();
    const handleKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        if (experimentalAsk) setExperimentalAsk(null);
        else {
          setModal(false);
          setSetup(false);
        }
      }
      if (event.key !== "Tab") return;
      const elements = focusable();
      const first = elements[0],
        last = elements[elements.length - 1];
      if (!first) {
        event.preventDefault();
        return;
      }
      if (
        event.shiftKey &&
        (document.activeElement === first ||
          !dialog?.contains(document.activeElement))
      ) {
        event.preventDefault();
        last.focus();
      } else if (
        !event.shiftKey &&
        (document.activeElement === last ||
          !dialog?.contains(document.activeElement))
      ) {
        event.preventDefault();
        first.focus();
      }
    };
    document.addEventListener("keydown", handleKey);
    return () => {
      document.removeEventListener("keydown", handleKey);
      previous?.focus();
    };
  }, [modal, setup, experimentalAsk]);
  useEffect(() => {
    if (
      !setupRequested.current ||
      state.job?.kind !== "bootstrap" ||
      state.job.running
    )
      return;
    setupRequested.current = false;
    if (!state.job.error && gs.fresh_destination) {
      setSetup(false);
      setPage("downloads");
      setToast({ key: "install.locationPrepared" });
    }
  }, [state.job, gs.fresh_destination]);
  const openCreator = (event: React.MouseEvent<HTMLAnchorElement>) => {
    event.preventDefault();
    void openCreatorProfile().catch(() =>
      setError({ key: "errors.browser.openFailed" }),
    );
  };
  const login = () => {
    setModal(true);
    void call("login");
  };
  return (
    <div className="app">
      <aside className="sidebar" inert={modal || setup || !!experimentalAsk}>
        <a
          className="brand"
          href="#"
          onClick={(e) => {
            e.preventDefault();
            setPage("library");
            setSelectedGame(null);
          }}
        >
          <span className="brand-icon">
            <Flame size={25} />
          </span>
          <span>
            ember<span className="brand-dot">.</span>
          </span>
        </a>
        <div className="nav-label">{t("nav.yourSpace")}</div>
        <nav aria-label={t("nav.mainLabel")}>
          {[
            { id: "library", label: t("nav.library"), icon: LayoutGrid },
            { id: "downloads", label: t("nav.updates"), icon: Download },
          ].map(({ id, label, icon: Icon }) => (
            <button
              key={id}
              aria-current={page === id ? "page" : undefined}
              className={"nav-item " + (page === id ? "active" : "")}
              onClick={() => {
                setPage(id);
                if (id === "library") setSelectedGame(null);
              }}
            >
              <Icon size={18} />
              {label}
              {id === "library" && (
                <span className="count">{games.length}</span>
              )}
              {id === "downloads" &&
                gameStates.some((g) => g.updates?.update_available) && (
                  <i className="dot" />
                )}
            </button>
          ))}
        </nav>
        <div className="side-divider" />
        <div className="nav-label">
          {" "}
          {t("library.gamesHeading")}{" "}
          <span>{String(games.length).padStart(2, "0")}</span>
        </div>
        {games.map((game) => (
          <button
            key={game.id}
            className={
              "game-nav" +
              (page === "library" && selectedGame?.id === game.id
                ? " active"
                : "")
            }
            aria-current={
              page === "library" && selectedGame?.id === game.id
                ? "true"
                : undefined
            }
            onClick={() => {
              setSelectedGame(game);
              setPickedId(game.id);
              setPage("library");
            }}
          >
            <div className="mini-art" style={artStyle(game)} />
            <span>
              {game.title}
              <small className="game-state">
                {gameNote(game)}
                {game.experimental && (
                  <b className="experimental-badge">
                    {t("experimental.badge")}
                  </b>
                )}
              </small>
            </span>
          </button>
        ))}
        <div className="sidebar-bottom">
          <div className="launcher-note">
            <Flame size={12} aria-hidden="true" /> {t("about.standalone")}
            <span>β</span>
          </div>
          <button
            aria-current={page === "settings" ? "page" : undefined}
            className={"nav-item " + (page === "settings" ? "active" : "")}
            onClick={() => setPage("settings")}
          >
            <Settings size={18} /> {t("nav.settings")}{" "}
          </button>
          <button
            className="profile"
            disabled={!state.connected && (operation || anyRunning)}
            onClick={state.connected ? () => setPage("settings") : login}
          >
            <div className={"avatar " + (state.connected ? "connected" : "")}>
              <ScanLine size={19} />
            </div>
            <div>
              <strong>
                {state.connected
                  ? t("account.stoveAccount")
                  : t("auth.connectAccount")}
              </strong>
              <small>
                {state.connected
                  ? t("account.manage")
                  : t("account.signInToStart")}
              </small>
            </div>
            {state.connected ? (
              <ChevronRight size={16} />
            ) : (
              <ChevronRight size={16} />
            )}
          </button>
        </div>
      </aside>
      <main inert={modal || setup || !!experimentalAsk}>
        <header>
          <div className="breadcrumb">
            <span>{t("nav.yourSpaceTitle")}</span>
            <ChevronRight size={13} />
            <strong>
              {page === "library"
                ? t("nav.library")
                : page === "downloads"
                  ? t("nav.updates")
                  : t("nav.settings")}
            </strong>
          </div>
          <div className="header-right">
            <span className="platform">
              <Monitor size={14} />
              {state.native_game
                ? "WINDOWS"
                : state.platform === "darwin"
                  ? "MACOS"
                  : "LINUX"}
            </span>
            <span
              className={"account-status " + (state.connected ? "online" : "")}
            >
              <i />
              {restoring
                ? t("auth.restoringSession")
                : state.connected
                  ? t("account.connected")
                  : t("account.notConnected")}
            </span>
          </div>
        </header>
        {state.account_warning && (
          <div className="session-notice" role="status">
            <p>{localize(state.account_warning)}</p>
          </div>
        )}
        {state.job?.kind === "restore_account" && state.job.error && (
          <div className="session-notice" role="status">
            <p>{localize(state.job.error)}</p>
          </div>
        )}
        {state.reauth_required && (
          <div className="session-notice" role="status">
            <ScanLine size={20} />
            <div>
              <strong>{t("auth.reconnectTitle")}</strong>
              <p>
                {anyRunning
                  ? t("auth.sessionCloseGameHint")
                  : t("auth.sessionNeedsQr")}
              </p>
            </div>
            <button
              className="outline"
              disabled={operation || anyRunning}
              onClick={login}
            >
              {" "}
              {t("auth.connectWithQr")}{" "}
            </button>
          </div>
        )}
        {page === "library" ? (
          <div className="content library">
            <div className="page-heading">
              {selectedGame ? (
                <button
                  className="library-back"
                  onClick={() => setSelectedGame(null)}
                >
                  <ArrowLeft size={16} /> {t("library.backToLibrary")}
                </button>
              ) : (
                <h1>{t("nav.library")}</h1>
              )}
              <span className="library-filter">
                {games.length === 1
                  ? t("library.oneGameAvailable")
                  : t("library.manyGamesAvailable", { count: games.length })}
              </span>
            </div>
            {selectedGame ? (
              <>
                <section className="hero" style={artStyle(selectedGame)}>
                  <div className="hero-art" />
                  <div className="hero-shade" />
                  <div className="hero-top">
                    <span className="genre">
                      {" "}
                      {t("library.genreBadge")} <span>·</span> DECKBUILDING
                    </span>
                    {focus === selectedGame && (
                      <span className="installed">
                        <Check size={12} />{" "}
                        {gs.game_installed
                          ? t("library.installedBadge")
                          : t("library.toInstallBadge")}
                      </span>
                    )}
                  </div>
                  <div className="hero-copy">
                    <div className="game-kicker">{selectedGame.publisher}</div>
                    <h2>
                      {selectedGame.hero.map((line, index) => (
                        <React.Fragment key={line}>
                          {index > 0 && <br />}
                          {line}
                        </React.Fragment>
                      ))}
                    </h2>
                    {selectedGame.tagline && (
                      <p>
                        {selectedGame.tagline[locale] ??
                          selectedGame.tagline.en}
                      </p>
                    )}
                    {focus !== selectedGame ? (
                      <p className="setup-note" role="note">
                        {t("library.installNotSupported")}
                      </p>
                    ) : (
                      <>
                        <div className="hero-actions">
                          <button
                            className="play primary"
                            disabled={
                              launchBlocked ||
                              stopping ||
                              state.phase === "loading"
                            }
                            onClick={
                              running
                                ? () => void callGame("stop_game")
                                : gs.recovery_needed ||
                                    gs.prepared ||
                                    gs.updates?.update_available
                                  ? () => setPage("downloads")
                                  : !gs.game_installed
                                    ? gs.fresh_destination
                                      ? () => setPage("downloads")
                                      : () => setSetup(true)
                                    : state.connected
                                      ? () => void callGame("launch")
                                      : login
                            }
                          >
                            {launchBlocked || stopping ? (
                              <LoaderCircle className="spin" size={19} />
                            ) : running ? (
                              <Square size={18} fill="currentColor" />
                            ) : (
                              <Play size={18} fill="currentColor" />
                            )}
                            {stopping
                              ? t("common.closing")
                              : gs.game_starting
                                ? t("library.starting")
                                : running
                                  ? t("library.closeGame")
                                  : launchBlocked
                                    ? t("common.preparing")
                                    : state.phase === "loading"
                                      ? t("common.loading")
                                      : gs.recovery_needed
                                        ? t("updates.recoverInstall")
                                        : gs.prepared
                                          ? t("library.reviewInstall")
                                          : gs.updates?.update_available
                                            ? t("library.updateGame")
                                            : !gs.game_installed
                                              ? t("install.installGame")
                                              : state.connected
                                                ? t("library.playNow")
                                                : t("auth.signIn")}
                            <ArrowUpRight size={18} />
                          </button>
                          {gs.stop?.result?.force_required === true &&
                            running && (
                              <button
                                className="outline"
                                disabled={busy || stopping}
                                onClick={() => void callGame("force_stop_game")}
                              >
                                {" "}
                                {t("library.forceClose")}{" "}
                              </button>
                            )}
                          <button
                            className="hero-secondary"
                            onClick={() => setPage("downloads")}
                            title={t("library.viewUpdates")}
                            aria-label={t("library.viewUpdates")}
                          >
                            <Download size={20} />
                          </button>
                        </div>
                        <div className="hero-foot">
                          <span className="live-dot" />
                          {running
                            ? state.native_game
                              ? t("library.gameRunning")
                              : t("library.gameRunningWine")
                            : gs.game_installed
                              ? t("library.availableInLibrary")
                              : t("library.installToStart")}
                          <span className="hero-foot-divider" />{" "}
                          {t("common.version")} {version}
                        </div>
                        {gs.game_installed && gs.sdk && !gs.sdk.tested && (
                          <p className="setup-note" role="status">
                            {t("library.sdkUntested")}
                          </p>
                        )}
                      </>
                    )}
                  </div>
                  <div className="hero-number">
                    {String(games.indexOf(selectedGame) + 1).padStart(2, "0")}{" "}
                    <span>/ {String(games.length).padStart(2, "0")}</span>
                  </div>
                </section>
                {focus === selectedGame && (
                  <div className="under-hero">
                    <div>
                      <ShieldCheck size={18} />
                      <span>{t("library.sessionYours")}</span>
                      <small>
                        {" "}
                        {state.remember_session
                          ? t("settings.rememberSessionVault")
                          : t("library.credentialsMemoryOnly")}{" "}
                      </small>
                    </div>
                    <button onClick={() => setPage("settings")}>
                      {" "}
                      {t("library.viewInstall")} <ArrowUpRight size={15} />
                    </button>
                  </div>
                )}
                <NewsPanel game={selectedGame} />
                {focus === selectedGame && (
                  <>
                    <div className="section-heading">
                      <h3>
                        {running
                          ? t("library.yourGame")
                          : gs.game_installed
                            ? t("library.gameAndAccount")
                            : t("library.startFirstGame")}
                      </h3>
                      <span>{t("library.launcherStatus")}</span>
                    </div>
                    <div className="status-grid">
                      <article>
                        <div className="tile-icon">
                          <Monitor size={19} />
                        </div>
                        <span>{t("library.gameEnvironment")}</span>
                        <strong>
                          {state.native_game
                            ? "Windows"
                            : state.platform === "darwin"
                              ? "macOS + Wine"
                              : "Linux + Wine"}
                        </strong>
                        <small>
                          {state.native_game
                            ? t("library.runsOnWindows")
                            : t("library.wineRequired")}
                        </small>
                      </article>
                      <article>
                        <div className="tile-icon">
                          <ShieldCheck size={19} />
                        </div>
                        <span>{t("account.stoveAccount")}</span>
                        <strong>
                          {state.connected
                            ? t("account.sessionConnected")
                            : t("account.connectionPending")}
                        </strong>
                        <button
                          onClick={
                            state.connected ? () => setPage("settings") : login
                          }
                        >
                          {state.connected
                            ? t("account.manage")
                            : t("auth.signInWithQr")}
                          <ArrowUpRight size={13} />
                        </button>
                      </article>
                      <article>
                        <div className="tile-icon">
                          <RefreshCw size={19} />
                        </div>
                        <span>{t("library.installedVersion")}</span>
                        <strong>
                          {gs.game_installed
                            ? t("common.versionValue", { version })
                            : t("library.notInstalled")}
                        </strong>
                        <button
                          disabled={operation}
                          onClick={() => {
                            setPage("downloads");
                            if (state.connected) void callGame("check_updates");
                          }}
                        >
                          {" "}
                          {t("library.checkUpdates")} <ArrowUpRight size={13} />
                        </button>
                      </article>
                    </div>
                  </>
                )}
              </>
            ) : (
              <section
                className="library-games"
                aria-label={t("library.gamesAria")}
              >
                {games.map((game) => (
                  <button
                    className="library-game-card"
                    key={game.id}
                    onClick={() => {
                      setSelectedGame(game);
                      setPickedId(game.id);
                    }}
                  >
                    {game.artwork ? (
                      <img src={game.artwork} alt="" />
                    ) : (
                      <div
                        className="library-game-art"
                        style={artStyle(game)}
                      />
                    )}
                    <div>
                      <span>
                        {gameNote(game)}
                        {game.experimental && (
                          <b className="experimental-badge">
                            {t("experimental.badge")}
                          </b>
                        )}
                      </span>
                      <h2>{game.title}</h2>
                      <p>{t("library.cardDescription")}</p>
                      <ChevronRight size={20} />
                    </div>
                  </button>
                ))}
              </section>
            )}
          </div>
        ) : page === "downloads" ? (
          <div className="content">
            <div className="page-heading">
              <div>
                <div className="eyebrow">{t("updates.eyebrow")}</div>
                <h1>{t("nav.updates")}</h1>
              </div>
              <button
                className="outline"
                disabled={operation}
                onClick={
                  state.connected ? () => void callGame("check_updates") : login
                }
              >
                <RefreshCw size={16} className={operation ? "spin" : ""} />{" "}
                {t("updates.checkVersion")}{" "}
              </button>
            </div>
            {installable.length > 1 && focus && (
              <GamePicker
                games={installable}
                value={focus.id}
                onChange={setPickedId}
              />
            )}
            {focus && (
              <section className="update-card" style={artStyle(focus)}>
                <div className="update-art" />
                <div className="update-info">
                  <span className="eyebrow">{focus.hero.join(" ")}</span>
                  <h2>
                    {gs.updates
                      ? gs.fresh_destination
                        ? t("updates.readyToPrepare")
                        : gs.updates.update_available
                          ? t("updates.updateAvailable")
                          : t("updates.upToDate")
                      : gs.fresh_destination
                        ? t("install.title", { game: focus.title })
                        : t("updates.checkGameVersion")}
                  </h2>
                  <p>
                    {gs.updates
                      ? t("updates.installedPublished", {
                          installed: version,
                          published: gs.updates.published_version,
                        })
                      : t("updates.connectToCheckPublished")}
                  </p>
                  {gs.game_installed && gs.sdk && !gs.sdk.tested && (
                    <p className="setup-note" role="status">
                      {t("library.sdkUntested")}
                    </p>
                  )}
                  <div className="update-actions">
                    <button
                      className="primary"
                      disabled={operation}
                      onClick={
                        state.connected ? () => void callGame("prepare") : login
                      }
                    >
                      <Download size={16} />
                      {!state.connected
                        ? t("updates.signInToDownload")
                        : gs.resumable_download
                          ? t("updates.resumeDownload")
                          : gs.fresh_destination
                            ? t("updates.downloadInstall")
                            : t("updates.prepareFiles")}
                    </button>
                    <button
                      className="outline"
                      disabled={operation || !gs.game_installed}
                      onClick={() => void callGame("verify")}
                    >
                      <ShieldCheck size={16} />{" "}
                      {t("updates.verifyInstall")}{" "}
                    </button>
                  </div>
                </div>
              </section>
            )}
            {state.job?.kind === "prepare" && state.job.running && (
              <section className="download-panel" aria-live="polite">
                <div className="download-heading">
                  <h3>
                    {state.job.cancelling
                      ? t("updates.cancelling")
                      : state.job.progress?.phase === "download"
                        ? t("updates.downloadingVerifying")
                        : t("updates.preparingDownload")}
                    {!jobHere && jobGame && (
                      <small>
                        {" "}
                        {t("library.jobOnGame", { game: jobGame.title })}
                      </small>
                    )}
                  </h3>
                  <button
                    className="outline"
                    disabled={busy || state.job.cancelling}
                    onClick={() =>
                      void call("cancel_download", {
                        game_id: state.job?.game_id,
                      })
                    }
                  >
                    {" "}
                    {t("common.cancel")}{" "}
                  </button>
                </div>
                {state.job.progress && (
                  <>
                    <progress
                      aria-label={t("updates.progressLabel")}
                      value={state.job.progress.downloaded_bytes}
                      max={Math.max(1, state.job.progress.total_bytes)}
                    />
                    <div className="download-stats">
                      <span>
                        {bytes(state.job.progress.downloaded_bytes)} /{" "}
                        {bytes(state.job.progress.total_bytes)}
                      </span>
                      <span>
                        {bytes(state.job.progress.bytes_per_second)}/s
                      </span>
                      <span>
                        {state.job.progress.eta_seconds != null
                          ? t("updates.minutesRemaining", {
                              minutes: formatNumber(
                                Math.ceil(state.job.progress.eta_seconds / 60),
                              ),
                            })
                          : t("updates.progress.calculating")}
                      </span>
                    </div>
                    {state.job.progress.path && (
                      <p className="download-path">
                        {t("updates.packageProgress", {
                          index: state.job.progress.package_index || 0,
                          count: state.job.progress.package_count || 0,
                          path: state.job.progress.path,
                        })}
                      </p>
                    )}
                  </>
                )}
                <small> {t("updates.downloadedFilesKept")} </small>
              </section>
            )}
            {gs.resumable_download && !state.job?.running && !gs.prepared && (
              <div className="info-box">
                <Download size={20} />
                <div>
                  <strong>
                    {t("updates.pendingDownloadVersion", {
                      version: gs.resumable_download.published_version,
                    })}
                  </strong>
                  <p> {t("updates.resumeHint")} </p>
                </div>
              </div>
            )}
            {gs.prepared_summary && (
              <section className="review-panel">
                <h3>
                  {gs.fresh_destination
                    ? t("updates.reviewNewInstall")
                    : t("updates.reviewBeforeApply")}
                </h3>
                <p>
                  {gs.fresh_destination
                    ? t("updates.newInstallSummary", {
                        version: gs.prepared_summary.published_version,
                        count: formatNumber(gs.prepared_summary.change_count),
                      })
                    : t("updates.versionChange", {
                        installed: gs.prepared_summary.installed_version,
                        published: gs.prepared_summary.published_version,
                        count: formatNumber(gs.prepared_summary.change_count),
                      })}
                </p>
                <ul>
                  {gs.prepared_summary.changes.map((x) => (
                    <li key={x.path}>
                      <span>{labelFor("updates.action", x.action)}</span>
                      <code>{x.path}</code>
                    </li>
                  ))}
                </ul>
                <button
                  className="primary"
                  disabled={operation || running || !!gs.recovery_needed}
                  onClick={() => void callGame("apply_update")}
                >
                  <ShieldCheck size={16} />
                  {gs.fresh_destination
                    ? t("install.installGame")
                    : t("updates.apply")}
                </button>
                {running && <small>{t("updates.closeGameToApply")}</small>}
              </section>
            )}
            {gs.recovery_needed && (
              <section className="review-panel recovery">
                <h3>{t("updates.operationNeedsRecovery")}</h3>
                <p> {t("updates.recoveryDescription")} </p>
                <button
                  className="outline"
                  disabled={operation || running}
                  onClick={() => void callGame("recover_update")}
                >
                  {" "}
                  {t("updates.recoverInstall")}{" "}
                </button>
              </section>
            )}
            <div className="job-panel">
              <div className="job-icon">
                {state.job?.running ? (
                  <LoaderCircle className="spin" />
                ) : panelJob?.error ? (
                  <AlertCircle />
                ) : (
                  <CheckCircle2 />
                )}
              </div>
              <div>
                <h3>
                  {state.job?.running
                    ? t("updates.operationInProgress")
                    : panelJob?.error
                      ? t("updates.result.failed")
                      : panelJob?.result?.cancelled === true
                        ? t("updates.downloadCancelled")
                        : gs.prepared
                          ? t("updates.result.prepared")
                          : panelJob?.result
                            ? t("updates.checkCompleted")
                            : t("updates.securePreparation")}
                </h3>
                <p>
                  {(state.job?.running && !jobHere && jobGame
                    ? t("library.jobOnGame", { game: jobGame.title })
                    : "") ||
                    localize(panelJob?.error) ||
                    (panelJob?.result?.installed === true
                      ? t("updates.result.published")
                      : panelJob?.result?.cancelled === true
                        ? t("updates.result.cancelledResumable")
                        : panelJob?.result?.applied === true
                          ? t("updates.result.applied")
                          : panelJob?.result?.recovered === true
                            ? t("updates.result.recovered")
                            : panelJob?.result?.matching !== undefined
                              ? t("updates.verifyResult", {
                                  matching: formatNumber(
                                    Number(panelJob.result.matching),
                                  ),
                                  files: formatNumber(
                                    Number(panelJob.result.files),
                                  ),
                                })
                              : panelJob?.result?.staged_packages !== undefined
                                ? t("updates.preparedPackages", {
                                    count: formatNumber(
                                      Number(panelJob.result.staged_packages),
                                    ),
                                  })
                                : t("updates.filesVerifiedBeforeModify"))}
                </p>
                <TermsActions
                  error={panelJob?.error}
                  onFail={setError}
                  onRetry={() =>
                    void callGame(panelJob?.kind ?? "check_updates")
                  }
                />
              </div>
            </div>
            <div className="info-box">
              <ShieldCheck size={20} />
              <div>
                <strong>{t("updates.backupRecoveryTitle")}</strong>
                <p> {t("updates.description")} </p>
              </div>
            </div>
          </div>
        ) : (
          <div className="content">
            <div className="page-heading">
              <div>
                <div className="eyebrow">{t("settings.eyebrow")}</div>
                <h1>{t("nav.settings")}</h1>
              </div>
            </div>
            <section className="settings-card language-settings">
              <div className="settings-title">
                <Monitor size={20} />
                <div>
                  <h3>{t("settings.launcherLanguage")}</h3>
                  <p>{t("settings.languageDescription")}</p>
                </div>
              </div>
              <label htmlFor="launcher-language">
                {t("settings.language")}
              </label>
              <select
                id="launcher-language"
                value={locale}
                onChange={(event) =>
                  setLocale(event.target.value as "en" | "es")
                }
              >
                <option value="en" lang="en">
                  English
                </option>
                <option value="es" lang="es">
                  Español
                </option>
              </select>
            </section>
            <section className="settings-card session-settings">
              <div className="settings-title">
                <ShieldCheck size={20} />
                <div>
                  <h3>{t("settings.accountPrivacy")}</h3>
                  <p>
                    {state.connected
                      ? t("settings.sessionConnected")
                      : t("settings.accountNotConnected")}
                  </p>
                </div>
              </div>
              <p>
                {" "}
                {state.remember_session
                  ? t("settings.vaultTokenNotice")
                  : t("settings.memoryOnlyNotice")}{" "}
              </p>
              <label className="remember-session">
                <input
                  type="checkbox"
                  checked={!!state.remember_session}
                  disabled={operation || anyRunning}
                  onChange={(event) =>
                    void call("account_settings", {
                      remember_session: event.target.checked,
                    })
                  }
                />
                <span className="remember-control" aria-hidden="true">
                  <Check size={12} strokeWidth={2.5} />
                </span>
                <span>{t("settings.rememberSession")}</span>
              </label>
              <p>{t("settings.rememberHint")}</p>
              <div className="session-actions">
                {state.remember_session && !state.connected && (
                  <button
                    className="outline"
                    disabled={operation || anyRunning}
                    onClick={() =>
                      void call("restore_session", { retry: true })
                    }
                  >
                    {t("settings.restoreSavedSession")}
                  </button>
                )}
                <button
                  className="outline"
                  disabled={operation || anyRunning}
                  onClick={state.connected ? () => void call("logout") : login}
                >
                  {state.connected ? (
                    <LogOut size={16} />
                  ) : (
                    <ScanLine size={16} />
                  )}{" "}
                  {state.connected
                    ? t("settings.disconnect")
                    : t("auth.signInWithQr")}
                </button>
              </div>
            </section>
            {state.connected && (
              <section className="settings-card">
                <h3>{t("settings.sessionRenewalTitle")}</h3>
                <p> {t("settings.renewDescription")} </p>
                <button
                  className="outline"
                  disabled={operation}
                  onClick={() => void call("renew_session")}
                >
                  <RefreshCw size={16} /> {t("settings.renewSession")}{" "}
                </button>
                {state.job?.result?.session_renewed === true && (
                  <p role="status">{t("settings.renewed")}</p>
                )}
                {state.job?.kind === "renew_session" && state.job.error && (
                  <p role="status">{localize(state.job.error)}</p>
                )}
              </section>
            )}
            {focus && (
              <section className="settings-card game-settings">
                <div className="settings-title">
                  <Settings size={20} />
                  <div>
                    <h3>
                      {t("settings.gameSettingsTitle", { game: focus.title })}
                    </h3>
                    <p>
                      {t("settings.gameSettingsDescription", {
                        game: focus.title,
                      })}
                    </p>
                  </div>
                </div>
                {installable.length > 1 && (
                  <GamePicker
                    games={installable}
                    value={focus.id}
                    onChange={setPickedId}
                  />
                )}
                {!state.native_game && (
                  <>
                    <label>
                      {t("settings.wineVersion")}
                      <select
                        className="runner-select"
                        value={gameRunner}
                        onChange={(e) => setGameRunner(e.target.value)}
                      >
                        <option value="">
                          {t("settings.useDefaultRunner")}
                        </option>
                        {gameRunner &&
                          !state.runners?.some(
                            (p) => p.path === gameRunner,
                          ) && <option value={gameRunner}>{gameRunner}</option>}
                        {state.runners?.map((p) => (
                          <option key={p.path} value={p.path}>
                            {p.kind === "proton"
                              ? `Proton · ${p.name}`
                              : `Wine · ${p.name}`}
                          </option>
                        ))}
                      </select>
                    </label>
                    <label className="remember-session">
                      <input
                        type="checkbox"
                        checked={gameEnvDefault}
                        onChange={(e) => setGameEnvDefault(e.target.checked)}
                      />
                      <span className="remember-control" aria-hidden="true">
                        <Check size={12} strokeWidth={2.5} />
                      </span>
                      <span>{t("settings.useDefaultEnv")}</span>
                    </label>
                    {!gameEnvDefault && (
                      <label>
                        {t("settings.envVariables")}
                        <textarea
                          value={gameEnv}
                          onChange={(e) => setGameEnv(e.target.value)}
                          spellCheck={false}
                          rows={3}
                          placeholder="__GLX_VENDOR_LIBRARY_NAME=mesa"
                        />
                        <small>{t("settings.envOnePerLine")}</small>
                      </label>
                    )}
                    <div className="settings-footer">
                      <button
                        className="outline"
                        disabled={operation || running}
                        onClick={() =>
                          void callGame("settings", {
                            overrides: {
                              runner: gameRunner || null,
                              env: gameEnvDefault ? null : gameEnv,
                            },
                          })
                        }
                      >
                        {t("settings.save")}
                      </button>
                    </div>
                  </>
                )}
              </section>
            )}
            <section className="settings-card">
              <div className="settings-title">
                <Folder size={20} />
                <div>
                  <h3>{t("settings.gameLocation")}</h3>
                  <p>
                    {gs.game_installed
                      ? t("settings.selectedInstallation")
                      : t("settings.prepareOrSelectInstall")}
                  </p>
                </div>
              </div>
              <code className="installation-path">
                {gs.game_directory || t("settings.gameNotInstalled")}
              </code>
              <button
                className="outline"
                disabled={operation || anyRunning}
                onClick={() => setSetup(true)}
              >
                {gs.game_installed
                  ? t("install.installElsewhere")
                  : t("install.installGame")}
              </button>
            </section>
            <details
              className="advanced-settings"
              open={advanced}
              onToggle={(event) => setAdvanced(event.currentTarget.open)}
            >
              <summary>
                {" "}
                {t("settings.advancedOptions")}{" "}
                <span>{t("settings.advancedSummary")}</span>
              </summary>
              <section className="settings-card">
                <div className="settings-title">
                  <HardDrive size={20} />
                  <div>
                    <h3>{t("settings.prepareFromScratch")}</h3>
                    <p>
                      {state.native_game
                        ? t("settings.newLibraryDescription")
                        : t("settings.newPrefixDescription")}
                    </p>
                  </div>
                </div>
                <label>
                  {state.native_game
                    ? t("settings.newLibraryFolder")
                    : t("settings.newPrefixFolder")}
                  <input
                    value={newPrefix}
                    onChange={(e) => setNewPrefix(e.target.value)}
                    spellCheck={false}
                    placeholder={
                      state.native_game
                        ? "C:\\Games\\EmberLibrary"
                        : "/path/to/EmberPrefix"
                    }
                  />
                </label>
                {!state.native_game && (
                  <label>
                    {t("settings.wineExecutable")}
                    <input
                      value={runner}
                      onChange={(e) => setRunner(e.target.value)}
                      spellCheck={false}
                    />
                  </label>
                )}
                <RunnerPicker
                  state={state}
                  runner={runner}
                  setRunner={setRunner}
                />
                <p>
                  {state.native_game
                    ? t("settings.nativeNewFolderDescription")
                    : t("settings.wineRequiredBootstrap")}{" "}
                  {t("install.thenConnectAndDownload")}{" "}
                </p>
                <button
                  className="primary"
                  disabled={operation || anyRunning || !newPrefix}
                  onClick={() =>
                    void callGame("bootstrap", { prefix: newPrefix, runner })
                  }
                >
                  {state.job?.kind === "bootstrap" && state.job.running ? (
                    <LoaderCircle className="spin" size={16} />
                  ) : (
                    <HardDrive size={16} />
                  )}
                  {state.native_game
                    ? t("settings.prepareLibraryAndConnect")
                    : t("settings.createPrefixAndConnect")}
                </button>
                {state.job?.kind === "bootstrap" && (
                  <p role="status">
                    {state.job.running
                      ? localize(state.job.detail) ||
                        t("install.preparingInstall")
                      : localize(state.job.error) ||
                        (state.job.result?.prefix_created
                          ? t("install.preparedResult")
                          : "")}
                  </p>
                )}
              </section>
              <section className="settings-card">
                <div className="settings-title">
                  <ShieldCheck size={20} />
                  <div>
                    <h3>{t("runtime.dependenciesTitle")}</h3>
                    <p>{t("settings.webview2Description")}</p>
                  </div>
                </div>
                <p> {t("runtime.officialInstallerNote")} </p>
                {!state.native_game && state.runtime_prefix && (
                  <p>
                    {t("settings.selectedPrefixLabel")} {state.runtime_prefix}
                  </p>
                )}
                <button
                  className="primary"
                  disabled={operation || running || !state.runtime_prefix}
                  onClick={() => void callGame("prepare_dependencies")}
                >
                  {depJob?.running ? (
                    <LoaderCircle className="spin" size={16} />
                  ) : (
                    <ShieldCheck size={16} />
                  )}{" "}
                  {t("runtime.prepareDependencies")}{" "}
                </button>
                {depJob && (
                  <p role="status">
                    {depJob.running
                      ? localize(depJob.detail) ||
                        t("runtime.checkingDependencies")
                      : localize(depJob.error) ||
                        (depJob.result?.runtime_ready
                          ? t("runtime.prepared", {
                              runtime: depJob.result.runtime_version
                                ? " · WebView2 " + depJob.result.runtime_version
                                : "",
                            })
                          : "")}
                  </p>
                )}
              </section>
              <section className="settings-card">
                <div className="settings-title">
                  <Folder size={20} />
                  <div>
                    <h3>{t("settings.gameInstallation")}</h3>
                    <p>
                      {state.native_game
                        ? t("settings.selectLibraryFolder")
                        : t("settings.selectPrefixFolder")}
                    </p>
                  </div>
                </div>
                {!state.native_game && (
                  <label>
                    {t("settings.winePrefix")}
                    <input
                      value={prefix}
                      onChange={(e) => {
                        setPrefix(e.target.value);
                        setRoot(
                          `${e.target.value.replace(/\/+$/, "")}/drive_c/Smilegate`,
                        );
                      }}
                      spellCheck={false}
                    />
                  </label>
                )}
                <label>
                  {" "}
                  {t("settings.smilegateFolder")}{" "}
                  <input
                    value={root}
                    onChange={(e) => setRoot(e.target.value)}
                    spellCheck={false}
                  />
                </label>
                {!state.native_game && (
                  <label>
                    {" "}
                    {t("settings.wineExecutable")}{" "}
                    <input
                      value={runner}
                      onChange={(e) => setRunner(e.target.value)}
                      spellCheck={false}
                    />
                  </label>
                )}
                <RunnerPicker
                  state={state}
                  runner={runner}
                  setRunner={setRunner}
                />
                {!state.native_game && (
                  <label>
                    {t("settings.envVariables")}
                    <textarea
                      value={env}
                      onChange={(e) => setEnv(e.target.value)}
                      spellCheck={false}
                      rows={3}
                      placeholder="__GLX_VENDOR_LIBRARY_NAME=mesa"
                    />
                    <small>
                      {t("settings.envOnePerLine")}{" "}
                      {t("settings.envAppliesToAll")}
                    </small>
                  </label>
                )}
                <div className="settings-footer">
                  <span> {t("errors.settings.closeGameBeforePaths")} </span>
                  <button
                    className="primary"
                    disabled={operation || anyRunning}
                    onClick={() =>
                      void callGame("settings", { root, runner, env })
                    }
                  >
                    {" "}
                    {t("settings.save")}{" "}
                  </button>
                </div>
              </section>
              <section className="settings-card">
                <div className="settings-title">
                  <Download size={20} />
                  <div>
                    <h3>{t("install.installInNewFolder")}</h3>
                    <p>
                      {state.native_game
                        ? t("settings.selectNewLibraryFolder")
                        : t("settings.selectFolderInPrefix")}
                    </p>
                  </div>
                </div>
                <label>
                  {" "}
                  {t("install.newSmilegateFolder")}{" "}
                  <input
                    value={newRoot}
                    onChange={(e) => setNewRoot(e.target.value)}
                    placeholder={
                      state.native_game
                        ? "C:\\Games\\EmberLibrary\\Smilegate"
                        : "/path/to/prefix/drive_c/EmberLibrary/Smilegate"
                    }
                    spellCheck={false}
                  />
                </label>
                <p> {t("settings.newInstallationDescription")} </p>
                <button
                  className="primary"
                  disabled={operation || anyRunning || !newRoot}
                  onClick={() =>
                    void callGame("new_installation", { root: newRoot, runner })
                  }
                >
                  {" "}
                  {t("install.selectNewDestination")}{" "}
                </button>
              </section>
            </details>
            <section className="settings-card uninstall-card">
              <div className="settings-title">
                <Trash2 size={20} />
                <div>
                  <h3>{t("settings.uninstallTitle")}</h3>
                  <p> {t("uninstall.description")} </p>
                </div>
              </div>
              <p> {t("uninstall.keepsLibrary")} </p>
              <code className="installation-path">
                {gs.game_directory || t("settings.noInstallSelected")}
              </code>
              {uninstallTarget && uninstallTarget === gs.game_directory ? (
                <div className="uninstall-review">
                  <p> {t("uninstall.confirmQuestion")} </p>
                  <div className="uninstall-actions">
                    <button
                      className="outline"
                      disabled={operation}
                      onClick={() => setUninstallTarget(null)}
                    >
                      {" "}
                      {t("common.cancel")}{" "}
                    </button>
                    <button
                      className="outline danger"
                      disabled={
                        operation ||
                        running ||
                        state.connected ||
                        !!gs.prepared ||
                        !!gs.recovery_needed ||
                        !gs.game_installed
                      }
                      onClick={() => {
                        void callGame("uninstall", {
                          path: uninstallTarget,
                          confirmed: true,
                        });
                        setUninstallTarget(null);
                      }}
                    >
                      <Trash2 size={16} /> {t("uninstall.confirm")}{" "}
                    </button>
                  </div>
                </div>
              ) : (
                <button
                  className="outline danger"
                  disabled={
                    operation ||
                    running ||
                    state.connected ||
                    !!gs.prepared ||
                    !!gs.recovery_needed ||
                    !gs.game_installed ||
                    !gs.game_directory
                  }
                  onClick={() => setUninstallTarget(gs.game_directory || null)}
                >
                  <Trash2 size={16} /> {t("settings.uninstallGame")}{" "}
                </button>
              )}
              {(running || state.connected) && (
                <p> {t("errors.uninstall.closeGameAndDisconnect")} </p>
              )}
              {(gs.prepared || gs.recovery_needed) && (
                <p> {t("errors.uninstall.finishPendingUpdate")} </p>
              )}
              {uninstallJob && (
                <p role="status">
                  {uninstallJob.running
                    ? t("uninstall.sendingToTrash")
                    : localize(uninstallJob.error) ||
                      (uninstallJob.result?.uninstalled
                        ? t("uninstall.result.done")
                        : "")}
                </p>
              )}
            </section>
            <div className="about">
              <Flame size={22} />
              <div>
                <strong>
                  Ember Launcher <span>{launcherVersion} · Beta</span>
                </strong>
                <p className="creator-credit">
                  {t("about.developedBy")}{" "}
                  <a
                    href="https://github.com/iRyzor"
                    onClick={openCreator}
                    target="_blank"
                    rel="noopener noreferrer"
                    aria-label={t("about.githubProfileLabel")}
                  >
                    Ryzor <ArrowUpRight size={12} aria-hidden="true" />
                  </a>
                </p>
                <p> {t("about.standaloneDisclaimer")} </p>
              </div>
            </div>
          </div>
        )}
        <footer>
          <span>
            <i className={"live-dot " + (!state.connected ? "muted" : "")} />
            {status}
          </span>
          <span>
            EMBER LAUNCHER <b>{launcherVersion}</b>
            <a
              className="footer-credit"
              href="https://github.com/iRyzor"
              onClick={openCreator}
              target="_blank"
              rel="noopener noreferrer"
              aria-label={t("about.githubProfileLabel")}
            >
              Ryzor <ArrowUpRight size={11} aria-hidden="true" />
            </a>
          </span>
        </footer>
      </main>
      {(error || toast) && (
        <div
          className={"toast " + (error ? "error" : "")}
          role={error ? "alert" : "status"}
        >
          {error ? <AlertCircle size={18} /> : <Check size={18} />}
          <span>{localize(error || toast)}</span>
          <TermsActions
            error={error}
            onFail={setError}
            onRetry={() => {
              const last = lastCall.current;
              setError(null);
              if (last) void call(last.action, last.payload);
              else void callGame("launch");
            }}
          />
          <button
            onClick={() => {
              setError(null);
              setToast(null);
            }}
            aria-label={t("toast.close")}
          >
            <X size={16} />
          </button>
        </div>
      )}
      {setup && (
        <div
          inert={!!experimentalAsk}
          className="modal-backdrop"
          onClick={(event) => {
            if (event.target === event.currentTarget) setSetup(false);
          }}
        >
          <section
            ref={dialogRef}
            className="modal setup-modal"
            role="dialog"
            aria-modal="true"
            aria-labelledby="setup-title"
            aria-describedby="setup-description"
          >
            <button
              className="modal-close"
              onClick={() => setSetup(false)}
              aria-label={t("install.closeDialog")}
            >
              <X size={20} />
            </button>
            <span className="modal-icon">
              <Download size={26} />
            </span>
            <h2 id="setup-title">
              {t("install.title", { game: focus?.title ?? "" })}
            </h2>
            <p id="setup-description">
              {" "}
              {t("install.setupDescription", { game: focus?.title ?? "" })}{" "}
            </p>
            <ol className="setup-steps">
              <li>{t("install.prepareLocation")}</li>
              <li>{t("auth.signInWithQr")}</li>
              <li>{t("install.downloadAndPlay")}</li>
            </ol>
            <div className="setup-location">
              <strong>{t("install.recommendedLocation")}</strong>
              <code>{newPrefix || t("install.loadingLocation")}</code>
            </div>
            <details className="setup-options">
              <summary>{t("install.changeLocation")}</summary>
              <label>
                {" "}
                {t("install.newFolder")}{" "}
                <input
                  value={newPrefix}
                  onChange={(event) => setNewPrefix(event.target.value)}
                  spellCheck={false}
                  disabled={operation}
                />
              </label>
            </details>
            {!state.native_game && (
              <p className="setup-note"> {t("settings.wineRequiredHint")} </p>
            )}
            {(error ||
              (state.job?.kind === "bootstrap" && state.job.error)) && (
              <p className="setup-error" role="alert">
                {localize(error || state.job?.error)}
              </p>
            )}
            <button
              className="primary"
              disabled={operation || anyRunning || !newPrefix.trim()}
              onClick={() => {
                setupRequested.current = true;
                void callGame("bootstrap", {
                  prefix: newPrefix.trim(),
                  runner,
                });
              }}
            >
              {operation ? (
                <LoaderCircle className="spin" size={18} />
              ) : (
                <Download size={18} />
              )}
              {operation
                ? t("install.preparingLocation")
                : t("install.prepareInstall")}
            </button>
            {state.job?.kind === "bootstrap" && state.job.running && (
              <p role="status">
                {localize(state.job.detail) || t("install.preparingComponents")}
              </p>
            )}
            <button
              className="setup-existing"
              disabled={operation}
              onClick={() => {
                setSetup(false);
                setAdvanced(true);
                setPage("settings");
              }}
            >
              {" "}
              {t("install.alreadyInstalled")}{" "}
            </button>
          </section>
        </div>
      )}
      {experimentalAsk && (
        <div
          className="modal-backdrop experimental-backdrop"
          onClick={(event) => {
            if (event.target === event.currentTarget) setExperimentalAsk(null);
          }}
        >
          <section
            ref={askRef}
            className="modal setup-modal"
            role="alertdialog"
            aria-modal="true"
            aria-labelledby="experimental-title"
            aria-describedby="experimental-description"
          >
            <button
              className="modal-close"
              onClick={() => setExperimentalAsk(null)}
              aria-label={t("common.cancel")}
            >
              <X size={20} />
            </button>
            <span className="modal-icon">
              <TriangleAlert size={26} />
            </span>
            <h2 id="experimental-title">
              {t("experimental.title", { game: experimentalAsk.game.title })}
            </h2>
            <p id="experimental-description">
              {t("experimental.body", {
                game: experimentalAsk.game.title,
                anticheat: experimentalAsk.game.anticheat ?? "",
              })}
            </p>
            <button
              className="primary"
              onClick={() => {
                const { run } = experimentalAsk;
                setExperimentalAsk(null);
                run();
              }}
            >
              {t("experimental.confirm")}
            </button>
            <button
              className="setup-existing"
              onClick={() => setExperimentalAsk(null)}
            >
              {t("common.cancel")}
            </button>
          </section>
        </div>
      )}
      {modal && (
        <div
          className="modal-backdrop"
          onClick={(e) => {
            if (e.target === e.currentTarget) setModal(false);
          }}
        >
          <section
            ref={dialogRef}
            className="modal"
            role="dialog"
            aria-modal="true"
            aria-labelledby="login-title"
          >
            <button
              className="modal-close"
              onClick={() => setModal(false)}
              aria-label={t("common.close")}
            >
              <X size={20} />
            </button>
            <span className="modal-icon">
              <ScanLine size={26} />
            </span>
            <div className="eyebrow">{t("auth.eyebrow")}</div>
            <h2 id="login-title">{t("auth.signInWithStove")}</h2>
            <p>
              {" "}
              {t("auth.qr.scanInstructions")} <br />
              {t("auth.qr.confirmLogin")}{" "}
            </p>
            <div className="qr-box">
              {state.image ? (
                <img
                  src={"data:image/png;base64," + state.image}
                  alt={t("auth.qr.imageAlt")}
                />
              ) : busy ? (
                <LoaderCircle size={35} className="spin" />
              ) : (
                <ScanLine size={45} />
              )}
            </div>
            <div className="qr-status" role="status">
              {state.phase === "qr_expired"
                ? t("auth.qr.expiredTitle")
                : localize(error) ||
                  (state.image
                    ? t("auth.qr.waitingConfirmation")
                    : t("auth.qr.generating"))}
            </div>
            <label className="remember-session">
              <input
                type="checkbox"
                checked={!!state.remember_session}
                disabled={operation}
                onChange={(event) =>
                  void call("account_settings", {
                    remember_session: event.target.checked,
                  })
                }
              />
              <span className="remember-control" aria-hidden="true">
                <Check size={12} strokeWidth={2.5} />
              </span>
              <span>{t("settings.rememberSession")}</span>
            </label>
            <button
              className="outline"
              disabled={busy}
              onClick={() => void call("login")}
            >
              <RefreshCw size={15} /> {t("auth.qr.generateAnother")}{" "}
            </button>
            <div className="modal-private">
              <ShieldCheck size={14} /> {t("auth.sessionLocalOnly")}{" "}
            </div>
          </section>
        </div>
      )}
    </div>
  );
}
createRoot(document.getElementById("root")!).render(<App />);
