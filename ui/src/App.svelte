<script lang="ts">
  import Icon from "./lib/Icon.svelte";
  import { Popover } from "bits-ui";
  import { onMount, tick } from "svelte";

  import {
    ApiFailure,
    askReplay,
    checkVersion,
    deleteEpisode,
    emptyBin,
    getEpisode,
    getEpisodeQuality,
    getEpisodeSimulated,
    getEpisodeEvents,
    getEpisodeStatistics,
    getEpisodeUploads,
    getEventKinds,
    getEpisodes,
    getProcesses,
    getProfiles,
    getReplay,
    getReplayOpening,
    getRobot,
    getSettings,
    getStorage,
    getStatus,
    getTasks,
    getUploads,
    type QualityFilter,
    restoreEpisode,
    retryUploads,
    runPreflight,
    type SessionChoice,
    startEpisode,
    stopEpisode,
    testDestination,
    watchEvents,
  } from "./lib/api";
  import type {
    EpisodeDetail,
    EpisodeQuality,
    EpisodeEvents,
    EpisodeStatistics,
    EpisodeUploads,
    VocabularyKind,
    EpisodeSummary,
    ProcessStatus,
    CheckRange,
    ProfilesOverview,
    ReplayStatus,
    RobotOverview,
    SettingsOverview,
    Status,
    Storage,
    TasksOverview,
    UploadsOverview,
  } from "./lib/api-types";
  import CaptureState from "./lib/CaptureState.svelte";
  import EpisodeList from "./lib/EpisodeList.svelte";
  import HealthChip from "./lib/HealthChip.svelte";
  import { health, LIVE, type Target } from "./lib/health";
  import LiveView from "./lib/LiveView.svelte";
  import Logo from "./lib/Logo.svelte";
  import PreflightPanel from "./lib/PreflightPanel.svelte";
  import { plain, rate, sentence, time } from "./lib/format";
  import { ratesOver, type Reading, withReading } from "./lib/stream-rates";
  import ProcessTable from "./lib/ProcessTable.svelte";
  import RecordButton from "./lib/RecordButton.svelte";
  import RobotReport from "./lib/RobotReport.svelte";
  import ReplayBar from "./lib/ReplayBar.svelte";
  import RobotPanel from "./lib/RobotPanel.svelte";
  import SessionPicker from "./lib/SessionPicker.svelte";
  import SettingsPanel from "./lib/SettingsPanel.svelte";
  import StorageSummary from "./lib/StorageSummary.svelte";
  import StreamTable from "./lib/StreamTable.svelte";
  import { type Measured, measure } from "./lib/uploads";
  import UploadsPanel from "./lib/UploadsPanel.svelte";
  import { type Playback, type Played, type Replaying, replayItems } from "./lib/viewer/replay";
  import { SimulatedTime } from "./lib/viewer/simulated";
  import { oneAtATime, Pace } from "./lib/poll";
  import Tabs from "./lib/Tabs.svelte";
  import { shortcut, SHORTCUTS } from "./lib/keys";

  /** Where the selected tab is remembered, in this browser only. */
  const TAB_KEY = "kapto.tab";

  /** The tabs, in order; a remembered tab no longer among them is ignored. */
  const TAB_IDS = ["live", "episodes", "uploads", "robot", "system"];

  /**
   * The tab first shown: the episodes, as the header's health chip says
   * whether anything needs attention and opens the tab that says more.
   */
  const FIRST_TAB = "episodes";

  function rememberedTab(): string {
    try {
      const remembered = localStorage.getItem(TAB_KEY);
      return remembered !== null && TAB_IDS.includes(remembered) ? remembered : FIRST_TAB;
    } catch {
      return FIRST_TAB;
    }
  }

  let tab = $state(rememberedTab());

  /** Where the side panel's being folded is remembered, in this browser only. */
  const FOLDED_KEY = "kapto.side-folded";

  function rememberedFolded(): boolean {
    try {
      return localStorage.getItem(FOLDED_KEY) === "yes";
    } catch {
      return false;
    }
  }

  let folded = $state(rememberedFolded());

  /**
   * Under the tablet's width the panel sits under the view, which takes the
   * page's width already: there it never folds.
   */
  const NARROW = "(max-width: 50rem)";
  let narrow = $state(matchMedia(NARROW).matches);
  onMount(() => {
    const query = matchMedia(NARROW);
    const changed = () => (narrow = query.matches);
    query.addEventListener("change", changed);
    return () => query.removeEventListener("change", changed);
  });
  const foldedNow = $derived(folded && !narrow);

  function fold(next: boolean) {
    folded = next;
    try {
      localStorage.setItem(FOLDED_KEY, next ? "yes" : "no");
    } catch {
      // Not remembered, then; it stays as it is for this page.
    }
  }

  /** Where the profile and task chosen for the next episode are remembered. */
  const SESSION_KEY = "kapto.session";

  function rememberedChoice(): SessionChoice {
    try {
      const remembered = JSON.parse(localStorage.getItem(SESSION_KEY) ?? "{}") as Partial<SessionChoice>;
      return {
        profile: typeof remembered.profile === "string" ? remembered.profile : null,
        task: typeof remembered.task === "string" ? remembered.task : null,
      };
    } catch {
      return { profile: null, task: null };
    }
  }

  let profiles = $state<ProfilesOverview | null>(null);
  let tasks = $state<TasksOverview | null>(null);
  let choice = $state<SessionChoice>(rememberedChoice());

  function choose(next: SessionChoice) {
    choice = next;
    try {
      localStorage.setItem(SESSION_KEY, JSON.stringify(next));
    } catch {
      // Not remembered, then; the choice still holds for this page.
    }
  }

  /** Reads the saved profiles and tasks again, and forgets a choice no longer among them. */
  async function refreshSessions() {
    try {
      [profiles, tasks] = await Promise.all([getProfiles(), getTasks()]);
      const usable = profiles.profiles.some((profile) => profile.id === choice.profile && profile.available);
      const known = tasks.tasks.some((task) => task.id === choice.task);
      if ((choice.profile !== null && !usable) || (choice.task !== null && !known)) {
        choose({ profile: usable ? choice.profile : null, task: known ? choice.task : null });
      }
    } catch (error) {
      problem = failure(error);
    }
  }

  /** Opens `id`, opening the panel too if it is folded: a tab chosen is one to see. */
  function select(id: string) {
    tab = id;
    if (folded) {
      fold(false);
    }
    try {
      localStorage.setItem(TAB_KEY, id);
    } catch {
      // Not remembered, then; nothing else depends on it.
    }
  }

  /** How often the status is asked for. */
  const POLL_MS = 1000;
  /** The status and the rest asked for every round, or less often while Kapto doesn't answer: at most 5 s apart. */
  const pace = new Pace(5);
  /** Rounds since the open episode's uploads were last asked for while none of them was going. */
  let settledRounds = 0;
  /** How many rounds apart an open episode's uploads are asked for while none is going or waiting. */
  const SETTLED_ROUNDS = 10;

  let kapto = $state("");
  /** A problem that stops the page working at all. */
  let fatal = $state<ApiFailure | null>(null);
  /** The last request's problem, shown until the next one succeeds. */
  let problem = $state<ApiFailure | null>(null);
  /**
   * Why the last order (record, stop) was refused, e.g. a disk too full to
   * record on: kept until the next order or dismissed, not cleared by the
   * next status answer.
   */
  let refused = $state<ApiFailure | null>(null);
  /**
   * Why the last status request failed, if it did: the status shown is then
   * the last one capture gave, not what is so now.
   */
  let statusFailure = $state<ApiFailure | null>(null);
  let status = $state<Status | null>(null);
  let rates = $state<Record<string, number>>({});
  let episodes = $state<EpisodeSummary[]>([]);
  let openEpisode = $state<EpisodeDetail | null>(null);
  let openQuality = $state<EpisodeQuality | null>(null);
  let openStatistics = $state<EpisodeStatistics | null>(null);
  let openEvents = $state<EpisodeEvents | null>(null);
  let openUploads = $state<EpisodeUploads | null>(null);
  /** The kinds of event that may be sent, to find episodes by. */
  let eventKinds = $state<VocabularyKind[]>([]);
  /** Only episodes with an event of this kind are listed, if set. */
  let eventFilter = $state<string | null>(null);
  let episodeFilter = $state<QualityFilter>("all");
  /** Whether the episodes listed are those in the bin. */
  let inBin = $state(false);
  let processes = $state<ProcessStatus[]>([]);
  let storage = $state<Storage | null>(null);
  /** What serve was started with; it doesn't change while the page is open. */
  let robot = $state<RobotOverview | null>(null);
  /** Why serve runs without the robot, if it does: the page shows the report. */
  const robotErrors = $derived(robot?.errors ?? []);
  /** The settings serve started with; they don't change while it runs. */
  let settings = $state<SettingsOverview | null>(null);
  let uploads = $state<UploadsOverview | null>(null);
  /** How fast each upload goes, from the progress it reported. */
  let uploadRates = $state.raw(new Map<string, Measured>());
  /** Bytes written per second while recording, from two storage readings. */
  let writing = $state<number | null>(null);
  let previousStorage: { at: number; staging: number } | null = null;
  let busy = $state(false);
  /** Pre-flight was asked to run again and hasn't answered yet. */
  let preflightRunning = $state(false);
  /** Whether the list of keys is shown. */
  let keysShown = $state(false);

  /** R records or stops; P folds the side panel or opens it; ? shows the keys, Esc hides them. */
  function appKey(event: KeyboardEvent) {
    const key = shortcut(event);
    if (key === "?") {
      keysShown = !keysShown;
    } else if (key === "escape" && keysShown) {
      keysShown = false;
    } else if (key === "r" && status !== null && !status.preview && !busy && !preflightRunning) {
      event.preventDefault();
      void act(recording ? stopEpisode : () => startEpisode(choice));
    } else if (key === "p" && !narrow) {
      fold(!folded);
    }
  }
  /**
   * The episode whose replay was asked for, and where it is: the live view
   * replays it once made, until "Back to live". `null` shows the live robot.
   */
  let replay = $state<ReplayStatus | null>(null);
  /** When the replayed episode was recorded, to name it. */
  let replayLabel = $state("");
  /**
   * Where the replay opens: a few seconds before this moment, in UTC
   * nanoseconds, if one was asked for when it was opened.
   */
  let replayAt = $state<number | null>(null);
  /** Changed to open the replay shown again, where `replayAt` says. */
  let replayAsked = $state(0);
  /** What the made replay shows and what happened in it, once read. */
  let replaying = $state.raw<Replaying | null>(null);
  /** Where the shown replay is playing, as the live view last said. */
  let playback = $state<Playback | null>(null);
  /** The moment the shown replay was at, as the live view last said, UTC milliseconds. */
  let playedAtMs: number | null = null;
  /** Whether the replay plays in its simulation's time, where it has one. */
  let inSimulatedTime = $state(false);
  /** The simulation's time the replay plays in, while it does. */
  const simulatedTime = $derived(inSimulatedTime ? (replaying?.simulated ?? null) : null);

  function backToLive() {
    replay = null;
    replayAt = null;
    replaying = null;
    playback = null;
    playedAtMs = null;
  }

  /** Takes where the live view's replay is, counted from its start. */
  function played(where: Played) {
    if (!replaying) {
      return;
    }
    playedAtMs = where.atMs;
    const start = replaying.opening.start_utc_ns / 1e6;
    const simulated = simulatedTime;
    const length = simulated ? simulated.lengthMs / 1000 : (replaying.opening.end_utc_ns / 1e6 - start) / 1000;
    const at = simulated ? simulated.played(where.atMs) / 1000 : (where.atMs - start) / 1000;
    playback = { playing: where.playing, at, length, over: where.over, simulated: simulated !== null };
  }

  /** Opens the replay shown again, a few seconds before `atNs` or at its start. */
  function reopen(atNs: number | null) {
    replayAt = atNs;
    replayAsked += 1;
    if (replaying) {
      replaying = { ...replaying, atMs: atNs === null ? null : atNs / 1e6, asked: replayAsked };
    }
  }

  /**
   * Reads what the replay shows and what happened in it, then shows it.
   * Before it is made, an episode with cameras shows them alone; once it
   * is, it carries on from where those were.
   */
  async function showReplay(made: ReplayStatus) {
    const id = made.episode;
    const before = replaying?.id === id && !replaying.opening.view_made ? playedAtMs : null;
    try {
      const [opening, events, quality, episode, ran] = await Promise.all([
        getReplayOpening(id),
        getEpisodeEvents(id).catch(() => null),
        getEpisodeQuality(id).catch(() => null),
        getEpisode(id).catch(() => null),
        getEpisodeSimulated(id).catch(() => null),
      ]);
      // Another episode asked for since, or its cameras shown already and the rest not yet made.
      if (replay?.episode !== id || (replaying?.id === id && !opening.view_made)) {
        return;
      }
      const atMs = before ?? (replayAt === null ? null : replayAt / 1e6);
      const span: [number, number] = [opening.start_utc_ns, opening.end_utc_ns];
      const run = ran?.simulated ?? null;
      const items = replayItems(events, quality, episode, span, run);
      const time = run ? new SimulatedTime(run, [span[0] / 1e6, span[1] / 1e6]) : null;
      const simulated = time?.covered ? time : null;
      replaying = { id, opening, items, atMs, asked: replayAsked, simulated, carriedOn: before !== null };
    } catch (error) {
      if (!(error instanceof ApiFailure && error.code === "viewer.replay_not_ready")) {
        problem = failure(error);
      }
    }
  }

  /** The latest readings, oldest first. */
  let readings: Reading[] = [];

  const recording = $derived(status?.capture.episode != null);

  /** Whether capture records, which the header says by its background. */
  const shellState = $derived(recording ? "recording" : "live");

  /**
   * The worst problem a tab holds, from the same list the health chip says
   * the worst of, so a problem is one colour wherever it is marked.
   */
  function worstOn(tab: Target["tab"]): "warning" | "danger" | null {
    const level = healthNow.problems.find((each) => each.target.tab === tab)?.level;
    return level === "warning" || level === "danger" ? level : null;
  }

  const tabs = $derived([
    { id: "live", label: "Live", icon: "pulse" as const, alert: worstOn("live") },
    { id: "episodes", label: episodes.length > 0 ? `Episodes (${episodes.length})` : "Episodes", icon: "list" as const },
    { id: "uploads", label: "Uploads", icon: "upload" as const, alert: worstOn("uploads") },
    // A package's warnings leave it usable: degraded, amber.
    {
      id: "robot",
      label: "Robot",
      icon: "arm" as const,
      alert: (robot?.warnings.length ?? 0) > 0 ? ("warning" as const) : null,
    },
    { id: "system", label: "System", icon: "chip" as const, alert: worstOn("system") },
  ]);

  /** What each stream is declared to send and whether it is kept, by stream. */
  const declared = $derived(Object.fromEntries((robot?.streams ?? []).map((s) => [s.name, s.rate_hz])));
  const kept = $derived(Object.fromEntries((robot?.streams ?? []).map((s) => [s.name, s.kept])));

  /** Everything wrong that the page knows of, from what it already asks for. */
  const healthNow = $derived(
    health({
      status,
      failure: statusFailure,
      rates,
      declared,
      kept,
      storage,
      processes,
      destinations: uploads?.destinations ?? [],
    }),
  );

  /**
   * Opens the tab where `target` is shown in full, brings it into view and
   * focuses it, ringed. With nothing wrong it only opens the Live tab: a
   * ring there would point at a problem there isn't.
   */
  async function showProblem(target: Target | null) {
    select(target?.tab ?? "live");
    await tick();
    if (target === null) {
      document.querySelector("aside")?.scrollTo({ top: 0 });
      return;
    }
    const shown = document.getElementById(target.anchor);
    shown?.scrollIntoView({ block: "center" });
    shown?.focus({ preventScroll: true });
  }

  function failure(error: unknown): ApiFailure {
    return error instanceof ApiFailure
      ? error
      : new ApiFailure({ code: "ui.page_failed", message: String(error), remedy: "Reload the page; if it happens again, report it with the message." });
  }

  async function refresh() {
    try {
      // Timed when asked rather than when answered: an answer the page is
      // too busy to take at once would otherwise look like a slower stream.
      const asked = performance.now();
      const next = await getStatus();
      const reading = {
        at: asked,
        received: new Map(next.capture.streams.map((s) => [s.stream, s.received])),
      };
      readings = withReading(readings, reading);
      rates = ratesOver(readings, next.capture.streams.map((s) => s.stream)) ?? rates;
      // An episode that ended is listed even if its announcement was missed,
      // the event stream reconnecting meanwhile: the status says it ended.
      const ended = status?.capture.episode;
      status = next;
      problem = null;
      statusFailure = null;
      pace.answered(true);
      if (ended != null && next.capture.episode !== ended) {
        void refreshEpisodes();
      }
    } catch (error) {
      problem = failure(error);
      statusFailure = problem;
      pace.answered(false);
    }
  }

  /** Asked for on its own, so it still shows while capture doesn't answer. */
  async function refreshProcesses() {
    try {
      processes = await getProcesses();
    } catch {
      // The status request reports why Kapto doesn't answer.
    }
  }

  async function refreshStorage() {
    try {
      const next = await getStorage();
      const now = performance.now();
      writing =
        recording && previousStorage
          ? rate(previousStorage.staging, next.staging_bytes, (now - previousStorage.at) / 1000)
          : null;
      previousStorage = { at: now, staging: next.staging_bytes };
      storage = next;
    } catch {
      // Shown as not known; the status request reports why Kapto doesn't answer.
      storage = null;
    }
  }

  async function refreshUploads() {
    try {
      const next = await getUploads();
      uploadRates = measure(uploadRates, next.uploads);
      uploads = next;
    } catch {
      // Shown as last known; the status request reports why Kapto doesn't answer.
    }
    // The open episode's, as they go up; once none is going or waiting,
    // only now and then, for what still changes: deleted here once verified.
    const id = openEpisode?.id;
    const going = uploads === null || uploads.waiting > 0 || uploads.uploads.some((upload) => upload.episode === id);
    settledRounds = going ? 0 : settledRounds + 1;
    if (id && (going || settledRounds % SETTLED_ROUNDS === 0)) {
      try {
        const episodeUploads = await getEpisodeUploads(id);
        if (openEpisode?.id === id) {
          openUploads = episodeUploads;
        }
      } catch {
        // Asked again on the next round.
      }
    }
  }

  /** Tries an episode's failed uploads again, then shows them queued. */
  async function retry(episode: string) {
    await retryUploads(episode);
    await refreshUploads();
  }

  async function showEpisode(id: string | null) {
    if (id === null) {
      openEpisode = null;
      openQuality = null;
      openStatistics = null;
      openEvents = null;
      openUploads = null;
      return;
    }
    try {
      [openEpisode, openQuality, openStatistics, openEvents, openUploads] = await Promise.all([
        getEpisode(id),
        getEpisodeQuality(id),
        getEpisodeStatistics(id),
        getEpisodeEvents(id),
        getEpisodeUploads(id),
      ]);
      problem = null;
    } catch (error) {
      problem = failure(error);
    }
  }

  async function refreshEpisodes() {
    try {
      episodes = await getEpisodes(20, episodeFilter, eventFilter, inBin);
    } catch (error) {
      problem = failure(error);
    }
  }

  function filterEpisodes(filter: QualityFilter) {
    episodeFilter = filter;
    void refreshEpisodes();
  }

  function filterByEvent(kind: string | null) {
    eventFilter = kind;
    void refreshEpisodes();
  }

  function showBin(shown: boolean) {
    inBin = shown;
    void showEpisode(null);
    void refreshEpisodes();
  }

  /** Runs `change`, an episode put in or out of the bin, then lists the episodes again. */
  async function binned(change: () => Promise<unknown>) {
    try {
      await change();
      await showEpisode(null);
    } catch (error) {
      problem = failure(error);
    }
    await refreshEpisodes();
  }

  /** How long after an episode ends the page waits for it to be checked. */
  const CHECKED_WITHIN_NS = 10 * 60 * 1e9;

  /** Whether `episode` ended recently enough to be checked any moment. */
  const awaitingCheck = (episode: { ended_utc_ns: number }) =>
    Date.now() * 1e6 - episode.ended_utc_ns < CHECKED_WITHIN_NS;

  /**
   * The worker checks each episode and reads its events a moment after it
   * is recorded, and nothing announces it: while a listed or open episode
   * that ended recently isn't checked or read yet, its results are asked
   * for again. Older
   * ones, e.g. recorded before the worker ran, aren't waited for.
   */
  async function refreshUnchecked() {
    // Filtered by an event, a new episode is only listed once its events
    // are read, so the list is asked for again until then.
    const unread = episodes.some((episode) => (episode.accepted == null || episode.events == null) && awaitingCheck(episode));
    if (unread || eventFilter !== null) {
      await refreshEpisodes();
    }
    const id = openEpisode?.id;
    if (id && openEpisode && awaitingCheck(openEpisode) && openQuality?.accepted == null) {
      try {
        // Worked out together, so asked for together.
        const [quality, statistics] = await Promise.all([getEpisodeQuality(id), getEpisodeStatistics(id)]);
        // Only if the same episode is still open.
        if (openEpisode?.id === id) {
          openQuality = quality;
          openStatistics = statistics;
        }
      } catch {
        // Asked again on the next round; the episode's own request reports why.
      }
    }
    if (id && openEpisode && awaitingCheck(openEpisode) && openEvents?.read === false) {
      try {
        const events = await getEpisodeEvents(id);
        if (openEpisode?.id === id) {
          openEvents = events;
        }
      } catch {
        // Asked again on the next round.
      }
    }
  }

  /**
   * Asks for an episode's replay; the viewer switches to it once made, a
   * few seconds before `moment` if one is given. The replay already shown
   * just moves there.
   */
  async function replayEpisode(id: string, moment: CheckRange | null = null) {
    if (replay?.episode === id && replay.state === "ready" && moment !== null) {
      reopen(moment.start_utc_ns);
      return;
    }
    const known = episodes.find((episode) => episode.id === id) ?? (openEpisode?.id === id ? openEpisode : null);
    replayLabel = known === null ? id : time(known.started_utc_ns);
    replaying = null;
    playback = null;
    playedAtMs = null;
    replayAt = moment?.start_utc_ns ?? null;
    try {
      replay = await askReplay(id);
      problem = null;
      // Its cameras play while the rest is made.
      if (replay.state !== "failed") {
        await showReplay(replay);
      }
    } catch (error) {
      problem = failure(error);
    }
  }

  /** While a replay is being made, asks how far it got. */
  async function refreshReplay() {
    const waiting = replay;
    if (waiting === null || waiting.state === "ready" || waiting.state === "failed") {
      return;
    }
    try {
      // Removed from the cache meanwhile, it is asked for again.
      const next =
        waiting.state === "not_made" ? await askReplay(waiting.episode) : await getReplay(waiting.episode);
      // Only if it is still the one asked for.
      if (replay?.episode === next.episode) {
        replay = next;
        if (next.state === "ready") {
          await showReplay(next);
        }
      }
    } catch {
      // Asked again on the next round; the status request reports why Kapto doesn't answer.
    }
  }

  async function act(order: () => Promise<unknown>) {
    busy = true;
    refused = null;
    try {
      await order();
      // A new phase counts from zero, which the next reading shows: the
      // readings are started again there, not here, where one asked for
      // before the order may still be on its way.
      await refresh();
      await refreshEpisodes();
    } catch (error) {
      refused = failure(error);
      // What failed, with what to do and "Record anyway", is on the live tab.
      if (refused.code === "capture.preflight_failed") {
        select("live");
      }
    } finally {
      busy = false;
    }
  }

  /** Runs pre-flight again; the status then carries the new run. */
  async function preflightAgain() {
    preflightRunning = true;
    refused = null;
    try {
      await runPreflight();
      await refresh();
    } catch (error) {
      refused = failure(error);
    } finally {
      preflightRunning = false;
    }
  }

  onMount(() => {
    let timer: ReturnType<typeof setInterval> | undefined;
    let looked: (() => void) | undefined;
    // An episode may start or end from elsewhere: `kapto episode`, the API,
    // another browser, or be recovered when capture starts again. The list
    // follows at once.
    const unwatch = watchEvents((event) => {
      if (event.event === "episode_ended" || event.event === "episode_recovered") {
        void refreshEpisodes();
        getEventKinds()
          .then((vocabulary) => (eventKinds = vocabulary.kinds))
          .catch(() => {
            // Episodes are still found by the kinds they hold.
          });
      }
    });
    checkVersion()
      .then((version) => {
        kapto = version.kapto;
        void refresh();
        void refreshProcesses();
        void refreshStorage();
        void refreshEpisodes();
        void refreshSessions();
        void refreshUploads();
        getRobot()
          .then((loaded) => (robot = loaded))
          .catch((error) => (problem = failure(error)));
        getSettings()
          .then((loaded) => (settings = loaded))
          .catch((error) => (problem = failure(error)));
        const polls = [refresh, refreshProcesses, refreshStorage, refreshUploads, refreshUnchecked, refreshReplay].map(oneAtATime);
        timer = setInterval(() => {
          // A page no one looks at asks nothing; looked at again, it asks at the next round.
          if (!document.hidden && pace.due()) {
            polls.forEach((poll) => poll());
          }
        }, POLL_MS);
        looked = () => {
          if (!document.hidden) {
            pace.now();
          }
        };
        document.addEventListener("visibilitychange", looked);
      })
      .catch((error) => (fatal = failure(error)));
    return () => {
      clearInterval(timer);
      if (looked) {
        document.removeEventListener("visibilitychange", looked);
      }
      unwatch();
    };
  });
</script>

<!-- The streams' counts: in the side panel, and in the view's health panels. -->
{#snippet streamTable()}
  <StreamTable streams={status?.capture.streams ?? []} known={status !== null} {rates} {recording} {declared} {kept} />
{/snippet}

<svelte:window onkeydown={appKey} />

{#if fatal}
  <main class="fatal">
    <h1><Logo />Kapto can't show this page</h1>
    <p>{fatal.message}</p>
    <p class="remedy">{fatal.remedy}</p>
    <p class="code">{fatal.code}</p>
    <!-- What the remedy says to do, at hand: the page asks Kapto again from the start. -->
    <button type="button" class="reload secondary" onclick={() => location.reload()}>Reload</button>
  </main>
{:else}
  <header data-state={shellState} data-level={healthNow.level}>
    <h1><Logo />Kapto</h1>
    <CaptureState
      {status}
      unreachable={problem !== null}
      replay={replay ? { label: replayLabel, shown: replaying !== null } : null}
      onlive={backToLive}
    />
    <!-- A preview records nothing: no session to choose, nothing to record. -->
    {#if !status?.preview}
      <SessionPicker
        {profiles}
        {tasks}
        {choice}
        disabled={recording || busy}
        onchange={choose}
        onopen={() => void refreshSessions()}
      />
    {/if}
    <Popover.Root bind:open={keysShown}>
      <Popover.Trigger class="keys-toggle" title="The keys for what you do most (?)"
        ><Icon name="keyboard" /> Keys</Popover.Trigger
      >
      <Popover.Portal>
        <!-- Its button says it opens a dialog; Bits UI leaves the role to us. -->
        <!-- Focus on the panel itself: a ring on Close, never pressed, says the wrong thing. -->
        <Popover.Content
          class="keys"
          role="dialog"
          aria-label="Keyboard shortcuts"
          tabindex={-1}
          sideOffset={6}
          align="end"
          onOpenAutoFocus={(event) => {
            event.preventDefault();
            (event.currentTarget as HTMLElement | null)?.focus();
          }}
        >
          <h2>Keys</h2>
          <dl>
            {#each SHORTCUTS as each (each.keys)}
              <dt><kbd>{each.keys}</kbd></dt>
              <dd>{each.does}</dd>
            {/each}
          </dl>
          <Popover.Close class="keys-close">Close</Popover.Close>
        </Popover.Content>
      </Popover.Portal>
    </Popover.Root>
    <HealthChip health={healthNow} onopen={() => void showProblem(healthNow.target)} />
    {#if !status?.preview}
      <RecordButton
        {recording}
        {busy}
        held={robotErrors.length > 0
          ? "The robot can't be served, so nothing can be recorded: its report says why"
          : status === null
            ? "Kapto can't reach the capture process, so nothing can be recorded"
            : preflightRunning
              ? "Pre-flight is running; recording can start once it ends"
              : null}
        onstart={() => act(() => startEpisode(choice))}
        onstop={() => act(stopEpisode)}
      />
    {/if}
  </header>

  {#if refused}
    <p class="problem {healthNow.level}" role="alert">
      {sentence(refused.message)} <span class="remedy">{refused.remedy}</span>
      <button type="button" class="dismiss" onclick={() => (refused = null)}>Dismiss</button>
    </p>
  {/if}
  <!-- The robot's report says it, with every problem: not said twice. -->
  {#if problem && robotErrors.length === 0}
    <p class="problem {healthNow.level}" role="alert" title={problem.message}>
      {plain(problem.message)} <span class="remedy">{problem.remedy}</span>
    </p>
  {/if}

  <main class:folded={foldedNow}>
    <section class="viewer">
      {#if replay}
        <ReplayBar
          {replay}
          label={replayLabel}
          {playback}
          onplayagain={() => reopen(null)}
          simulatable={replaying?.simulated != null}
          {inSimulatedTime}
          onsimulated={(on) => (inSimulatedTime = on)}
        />
      {/if}
      {#if status}
        <LiveView
          port={status.viewer.stream_port}
          replay={replaying}
          {simulatedTime}
          onplayed={played}
          onleave={backToLive}
          layout={robot?.layout ?? null}
          roles={robot?.roles ?? []}
          pauseSilence={robot?.pause_silence ?? null}
          health={streamTable}
          packageId={robot?.package ?? null}
          recordedOnly={(robot?.streams ?? []).filter((each) => !each.decoder).map((each) => each.name)}
          tallies={Object.fromEntries((status?.capture.streams ?? []).map((each) => [each.stream, each.live_view]))}
          previewing={!!status.preview}
        />
      {:else if robotErrors.length > 0}
        <RobotReport errors={robotErrors} />
      {:else}
        <!-- Where the robot would be: what keeps it away and what to do. -->
        <div class="no-view" role="status">
          {#if problem}
            <!-- The banner above says what is wrong and what to do: said once. -->
            <h2>No live view</h2>
            <p>Nothing to show until Kapto can ask the capture process what it receives: the message above says why, and what to do.</p>
            <p class="remedy">The page tries again by itself every few seconds.</p>
          {:else}
            <p>Connecting to Kapto…</p>
          {/if}
        </div>
      {/if}
    </section>
    <aside aria-label="Side panel">
      <Tabs {tabs} selected={tab} onselect={select} folded={foldedNow} onfold={narrow ? undefined : fold} />
      {#if !foldedNow}
        <div role="tabpanel" id="panel-{tab}" aria-labelledby="tab-{tab}">
          {#if tab === "episodes"}
            <h2>Episodes</h2>
            <EpisodeList
              {episodes}
              open={openEpisode}
              quality={openQuality}
              statistics={openStatistics}
              events={openEvents}
              uploads={openUploads}
              destinations={uploads?.destinations ?? []}
              kinds={eventKinds}
              {eventFilter}
              onevent={filterByEvent}
              filter={episodeFilter}
              onselect={(id) => void showEpisode(id)}
              onfilter={filterEpisodes}
              {replay}
              onreplay={(id, moment) => void replayEpisode(id, moment)}
              onretry={retry}
              {inBin}
              onbin={showBin}
              keepDays={Number(settings?.settings.find((setting) => setting.key === "bin.keep_days")?.value ?? 7)}
              ondelete={(id) => void binned(() => deleteEpisode(id))}
              onrestore={(id) => void binned(() => restoreEpisode(id))}
              onempty={() => void binned(() => emptyBin())}
            />
          {:else if tab === "uploads"}
            <h2>Uploads</h2>
            <UploadsPanel
              overview={uploads}
              measured={uploadRates}
              marker={settings?.settings.find((setting) => setting.key === "upload.marker")?.value !== "false"}
              onretry={retry}
              ontest={testDestination}
            />
          {:else if tab === "robot"}
            {#if robot}
              <RobotPanel {robot} values={status?.capture.values ?? []} />
            {:else}
              <p class="unknown">Not known yet.</p>
            {/if}
          {:else if tab === "system"}
            <h2>Processes</h2>
            <ProcessTable {processes} />
            {#if settings}
              <h2>Settings</h2>
              <SettingsPanel {settings} />
            {/if}
          {:else}
            <h2 id={LIVE.preflight} class="anchor" tabindex="-1">Pre-flight</h2>
            <PreflightPanel
              run={status?.capture.preflight ?? null}
              {recording}
              running={preflightRunning}
              busy={busy || status === null}
              onrun={() => void preflightAgain()}
              onrecordanyway={(waive) => act(() => startEpisode(choice, waive))}
            />
            <h2 id={LIVE.streams} class="anchor" tabindex="-1">Streams</h2>
            <!-- Its rows are where the header's health chip opens a stream's problem. -->
            <StreamTable streams={status?.capture.streams ?? []} known={status !== null} {rates} {recording} {declared} {kept} anchored />
            <h2 id={LIVE.storage} class="anchor" tabindex="-1">Storage</h2>
            <StorageSummary {storage} {writing} />
          {/if}
        </div>
      {/if}
    </aside>
  </main>

  <footer>Kapto {kapto}</footer>
{/if}

<style>
  header {
    display: flex;
    align-items: center;
    gap: var(--space-4);
    padding: var(--space-3) var(--space-4);
    border-top: 3px solid var(--accent);
    border-bottom: 1px solid var(--line);
    background: var(--panel);
  }
  /* The capture's state at a glance, from across the room. */
  header[data-state="recording"] {
    border-top-color: var(--danger-fill);
    background: var(--danger-background);
  }
  /* Something wrong: the bar in the colour of the worst, as the health
     chip says it, over recording's own red. */
  header[data-level="warning"] {
    border-top-color: var(--warning);
  }
  header[data-level="danger"] {
    border-top-color: var(--danger);
  }
  h1 {
    display: flex;
    align-items: center;
    gap: 0.4em;
    margin: 0;
    font-size: var(--text-xl);
  }
  main {
    display: grid;
    grid-template-columns: minmax(0, 2fr) minmax(20rem, 1fr);
    gap: 1rem;
    flex: 1 1 0;
    min-height: 0;
    padding: 1rem;
  }
  /* On a smaller screen (a tablet beside the robot), the panel gets the
     room its tables need. */
  @media (max-width: 80rem) {
    main {
      grid-template-columns: minmax(0, 3fr) minmax(24rem, 2fr);
    }
  }
  /* Folded, the panel is a strip of its tabs' icons and the view takes the rest. */
  main.folded {
    grid-template-columns: minmax(0, 1fr) auto;
  }
  .viewer {
    display: flex;
    flex-direction: column;
    min-height: 20rem;
  }
  .no-view {
    display: flex;
    flex: 1;
    flex-direction: column;
    justify-content: center;
    align-items: center;
    gap: var(--space-2);
    max-width: 36rem;
    text-align: center;
    margin: 0 auto;
    padding: var(--space-6);
  }
  .no-view h2 {
    color: var(--text);
    font-size: var(--text-lg);
  }
  .no-view p {
    margin: 0;
  }
  aside {
    overflow-y: auto;
  }
  /* One inset on both sides, so headings, text, tables and cards start on
     one line, in line with the tabs, and nothing ends against the panel's
     edge or under its scrollbar. */
  [role="tabpanel"] {
    padding-inline: var(--inset);
  }
  /* A table's outer cells give up their own padding to the panel's, so
     their text lines up with the headings above them. */
  [role="tabpanel"] :global(:is(th, td):first-child) {
    padding-left: 0;
  }
  [role="tabpanel"] :global(:is(th, td):last-child) {
    padding-right: 0;
  }
  .unknown {
    color: var(--muted);
  }
  header :global(.keys-toggle) {
    display: inline-flex;
    align-items: center;
    gap: var(--space-2);
    padding: 0 var(--space-3);
    border: 1px solid var(--control-line);
    border-radius: var(--radius);
    background: transparent;
    color: var(--muted);
    font: inherit;
    font-size: var(--text-sm);
    height: var(--control-height);
    cursor: pointer;
  }
  /* What it opened is shown: as every button that opens a panel, lit. */
  header :global(.keys-toggle[data-state="open"]) {
    border-color: var(--text);
    background: var(--raised);
    color: var(--text);
  }
  header :global(.keys-toggle:focus-visible) {
    outline: 2px solid var(--ring);
    outline-offset: 2px;
  }
  /* The popover is drawn outside the header, so its rules are global. */
  :global(.keys) {
    z-index: 40;
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
    width: 26rem;
    max-width: calc(100vw - 2rem);
    padding: var(--space-4);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--raised);
    color: var(--text);
    font-family: var(--font-ui);
    box-shadow: var(--shadow-floating);
  }
  :global(.keys h2) {
    margin: 0;
    font-size: var(--text-md);
  }
  :global(.keys:focus) {
    outline: none;
  }
  :global(.keys dl) {
    display: grid;
    grid-template-columns: max-content 1fr;
    gap: var(--space-2) var(--space-3);
    margin: 0;
  }
  :global(.keys dd) {
    margin: 0;
  }
  :global(.keys kbd) {
    padding: 0.05rem 0.4rem;
    border: 1px solid var(--control-line);
    border-radius: var(--radius);
    font-family: var(--font-data);
  }
  :global(.keys-close) {
    align-self: flex-end;
    height: var(--control-height);
    padding: 0 var(--space-3);
    border: 1px solid var(--control-line);
    border-radius: var(--radius);
    background: transparent;
    color: var(--text);
    font: inherit;
    cursor: pointer;
  }
  :global(.keys-close:focus-visible) {
    outline: 2px solid var(--ring);
    outline-offset: 2px;
  }
  /* In the colour of the worst health item, as the bar above and the chip. */
  .problem {
    margin: 0;
    padding: 0.5rem 1rem;
    border-left: 3px solid var(--warning);
    background: var(--warning-background);
    color: var(--text);
  }
  .problem.danger {
    border-left-color: var(--danger);
    background: var(--danger-background);
  }
  .remedy {
    color: var(--muted);
  }
  .dismiss {
    height: var(--control-height);
    margin-left: 0.75rem;
    padding: 0 var(--space-3);
    border: 1px solid var(--control-line);
    border-radius: var(--radius);
    background: none;
    color: var(--text);
    font: inherit;
    font-size: var(--text-sm);
    cursor: pointer;
  }
  .fatal {
    display: block;
    max-width: 40rem;
    margin: 4rem auto;
    height: auto;
  }
  .code {
    color: var(--muted);
    font-family: var(--font-data);
  }
  .reload {
    gap: var(--space-2);
  }
  footer {
    padding: 0 1rem;
    color: var(--muted);
    font-size: var(--text-xs);
  }
  @media (max-width: 50rem) {
    main {
      grid-template-columns: 1fr;
      flex: none;
    }
    .viewer {
      height: 60vh;
    }
  }
</style>
