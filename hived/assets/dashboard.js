// hive dashboard (docs/components/dashboard.md). No build step.
// Routes: #/ projects · #/p/<project> board · #/p/<project>/t/<task> task detail ·
// #/p/<project>/settings the project's hive.toml as a form ·
// #/p/<project>/timeline[/t/<task>] the event log as lanes over time (timeline.js).
// Live: the project's state from GET /api/projects/{p}, then new events from the
// server-sent stream; each event is added to the log and the state is fetched again.
// Actions (tick, answer, approve, send back, release, save settings) go to hived's write
// routes with the X-Hive-Token header from <meta name="hive-token">; the page shows the
// result or the error's text, and the stream brings the change in.
"use strict";

const STAGES = ["backlog", "spec", "planned", "building", "verifying", "review", "needs-you", "done", "blocked"];
const STAGE_LABEL = {
  backlog: "Backlog", spec: "Spec", planned: "Planned", building: "Building", verifying: "Verifying",
  review: "Review", "needs-you": "Needs you", done: "Done", blocked: "Blocked",
};
// Columns shown even when empty; the rest appear only when a task is in them.
const ALWAYS = new Set(["planned", "building", "verifying", "review", "done"]);
const LEVELS = ["lead", "senior", "junior"];
const REASON_LABEL = {
  "manual-check": "Manual check", merge: "Merge", decision: "Decision",
  answer: "Answer", permission: "Permission", "gate-exhausted": "Gate gave up",
};
// docs/roles.md: what each does and its default level.
const ROLES = [
  ["product", "Product", "Direction, scope, what done means", "lead"],
  ["architect", "Architect", "Interfaces and structure; splits specs into tasks", "lead"],
  ["designer", "Designer", "UI and interaction design; checks built UI", "senior"],
  ["developer", "Developer", "Builds one task to its spec", "senior"],
  ["tester", "Tester", "Tries to break things; writes tests", "junior"],
  ["reviewer", "Reviewer", "Finds bugs and rule breaks", "lead"],
  ["analyst", "Analyst", "Benchmarks and numbers", "junior"],
  ["writer", "Writer", "Docs and release notes", "junior"],
];
const ROLE_LABEL = Object.fromEntries(ROLES.map(([k, label]) => [k, label]));
// Stages a task can be sent back to building from (Stage::can_move_to).
const BACK_FROM = new Set(["verifying", "review", "needs-you"]);
const MAX_EVENTS = 1000;
// Stage::can_move_to without the moves into blocked and out of done/blocked: a Rust test compares this
// line with hived's table (hived/tests/start_requested.rs), so keep it on one line.
const CAN_MOVE = {"backlog":["spec"],"spec":["planned"],"planned":["building"],"building":["planned","verifying"],"verifying":["building","review","needs-you"],"review":["building","needs-you","done"],"needs-you":["building","review","done"]};
const MERGE_TEXT = "Merges go through the organiser.";
const START_WAIT_MS = 120000;
const DQ_IDLE_MS = 60000;

const S = {
  route: { view: "projects" },
  mode: null,       // "project" or "settings" once a project is open
  projects: [],
  name: null,       // project shown
  state: null,      // its ProjectState
  events: [],       // oldest first, by id
  lastId: 0,
  es: null,         // the open stream's AbortController
  refreshTimer: null,
  filter: { task: "", agent: "", kind: "" },
  // Actions in flight, inline forms open, typed text and results, by key ("need:T5:approve").
  ui: { open: {}, text: {}, busy: {}, msg: {}, approved: {} },
  timeline: null,   // {task, events, loading, error}: GET .../events?task= for the open task
  tab: null,        // the project view shown: "board" or "timeline"
  tl: null,         // the Timeline view while it's open (timeline.js)
  settings: null,   // the settings screen; see loadSettings
  drag: null,       // the card held in a drag: {id, from, target, mode}
  dq: null,         // the open drop question: {id, from, to}
  approvePlans: false, // [workflow] approve_plans = "yes" and some task is in spec: offer Approve plan
};

// ---------- small helpers ----------

function h(tag, attrs, ...kids) {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs || {})) {
    if (v == null || v === false) continue;
    if (k === "class") el.className = v;
    else if (k.startsWith("on")) el.addEventListener(k.slice(2), v);
    else if (k === "dataset") Object.assign(el.dataset, v);
    else if (k === "value" || k === "checked") el[k] = v;
    else el.setAttribute(k, v === true ? "" : v);
  }
  for (const kid of kids.flat(Infinity)) {
    if (kid == null || kid === false) continue;
    el.append(kid instanceof Node ? kid : String(kid));
  }
  return el;
}
const $ = (id) => document.getElementById(id);
/** Replaces an element's children, skipping null and false. */
const put = (el, ...kids) => el.replaceChildren(...kids.flat(Infinity).filter((k) => k != null && k !== false));
const since = (ts) => (ago(ts) === "now" ? "just now" : `${ago(ts)}`);
const cap = (s) => s.charAt(0).toUpperCase() + s.slice(1);
const plural = (n, one, many) => `${n} ${n === 1 ? one : many || one + "s"}`;
const enc = encodeURIComponent;

function ago(ts) {
  const t = Date.parse(ts);
  if (Number.isNaN(t)) return "";
  const s = Math.max(0, Math.round((Date.now() - t) / 1000));
  if (s < 45) return "now";
  const m = Math.round(s / 60);
  if (m < 60) return `${m}m`;
  const hr = Math.floor(m / 60);
  if (hr < 24) return m % 60 && hr < 10 ? `${hr}h ${m % 60}m` : `${hr}h`;
  return `${Math.floor(hr / 24)}d`;
}
function clock(ts) {
  const d = new Date(ts);
  if (Number.isNaN(d.getTime())) return ts;
  return d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit", hour12: false });
}

async function getJSON(url) {
  const r = await fetch(url, { headers: { accept: "application/json" } });
  if (!r.ok) {
    let msg = `${r.status}`;
    try { msg = (await r.json()).error || msg; } catch (_) { /* not JSON */ }
    const err = new Error(msg);
    err.status = r.status;
    throw err;
  }
  return r.json();
}

/** hived's token for write routes, from the page it served. */
function token() {
  for (const m of document.querySelectorAll('meta[name="hive-token"]')) if (m.content) return m.content;
  return "";
}

/** A write route: JSON in and out, the token header; throws with hived's error text. */
async function send(method, url, body) {
  const r = await fetch(url, {
    method,
    headers: { "content-type": "application/json", accept: "application/json", "X-Hive-Token": token() },
    body: JSON.stringify(body || {}),
  });
  let data = null;
  try { data = await r.json(); } catch (_) { /* empty or not JSON */ }
  if (!r.ok) {
    const err = new Error((data && data.error) || `${r.status} ${r.statusText}`.trim());
    err.status = r.status;
    throw err;
  }
  return data;
}
function errText(e) {
  if (e.status === 401) return `hived refused the token: ${e.message}. Reload the page to pick up a new one.`;
  if (e.status === 404 && /^404/.test(e.message)) return "This hived doesn't have that action yet (404). Update hived.";
  if (!e.status) return `Can't reach hived: ${e.message}`;
  return e.message;
}

function banner(msg) {
  const b = $("banner");
  // While the stream reconnects the board is hidden: keep saying why rather than a blank page.
  if (!msg && isStale()) msg = "reconnecting…";
  b.hidden = !msg;
  b.textContent = msg || "";
}

function setLive(mode) {
  const el = $("live");
  el.className = "live " + (mode === "live" ? "on" : mode === "wait" ? "wait" : "");
  el.querySelector("span").textContent = mode === "live" ? "live" : mode === "wait" ? "reconnecting…" : "offline";
}

/** True while keepFocus puts focus back: the person didn't move it (timeline.js opens nothing). */
let restoringFocus = false;

/** Runs a redraw, keeping focus and the caret in the control with the same data-fk. */
function keepFocus(fn) {
  const a = document.activeElement;
  const key = a && a.dataset ? a.dataset.fk : null;
  let sel = null;
  try { if (key && typeof a.selectionStart === "number") sel = [a.selectionStart, a.selectionEnd]; } catch (_) { /* no selection */ }
  fn();
  if (!key) return;
  const b = document.querySelector(`[data-fk="${CSS.escape(key)}"]`);
  if (!b || b === document.activeElement) return;
  restoringFocus = true;
  try { b.focus({ preventScroll: true }); } finally { restoringFocus = false; }
  if (sel) try { b.setSelectionRange(sel[0], sel[1]); } catch (_) { /* not a text field */ }
}

// A redraw replaces the cards, so a button can move, or go stale between press and click, and
// a field being typed in can jump. Redraws that hived's updates bring wait while the person is
// pressing, moving the pointer over the cards, or typing, and run once their hands are off.
// Moving the pointer holds them for at most MOVE_CAP_MS, so a hand resting on a jittery
// trackpad doesn't stop updates; a press that never sees its release counts for PRESS_CAP_MS.
const HOLD_MS = 1200;
const TYPE_MS = 3000;
const MOVE_CAP_MS = 8000;
const PRESS_CAP_MS = 10000;
const hands = { down: 0, moved: 0, typed: 0, since: 0, pending: new Set(), timer: null };

function handsBusy() {
  // A card held in a drag, or a drop question open, holds redraws like a press (T13).
  const now = Date.now();
  // An open question holds them while it's being used, not forever (a forgotten one lets updates through).
  if (S.drag || S.ui.busy.drag) return true;
  if (S.dq && now - Math.max(S.dq.at || 0, hands.typed, hands.moved) < DQ_IDLE_MS) return true;
  if (hands.down && now - hands.down < PRESS_CAP_MS) return true;
  if (now - hands.typed < TYPE_MS) return true;
  return now - hands.moved < HOLD_MS && !(hands.pending.size && now - hands.since > MOVE_CAP_MS);
}

/** Runs a background redraw now, or once the person's hands are off the page. */
function whenIdle(fn) {
  if (!handsBusy()) { keepFocus(fn); return; }
  if (!hands.pending.size) hands.since = Date.now();
  hands.pending.delete(fn); // re-added last, so a held toast check runs after the redraw before it
  hands.pending.add(fn);
  if (!hands.timer) hands.timer = setTimeout(flushHeld, 300);
}

function flushHeld() {
  hands.timer = null;
  if (!hands.pending.size) return;
  if (handsBusy()) { hands.timer = setTimeout(flushHeld, 300); return; }
  const fns = [...hands.pending];
  hands.pending.clear();
  keepFocus(() => fns.forEach((f) => { try { f(); } catch (e) { console.error(e); } }));
}

const onCards = (e) => !!e.target?.closest?.("#needs, #decided, #board, #drawer, #timeline, .project-card");
const release = () => { if (hands.down) { hands.down = 0; hands.moved = Date.now(); } };
document.addEventListener("pointerdown", (e) => {
  // Only a plain left press: a right- or ctrl-click opens a menu that eats the release.
  if (onCards(e) && e.button === 0 && !e.ctrlKey) hands.down = Date.now();
}, true);
for (const k of ["pointerup", "pointercancel", "contextmenu"]) document.addEventListener(k, release, true);
window.addEventListener("blur", release);
document.addEventListener("pointermove", (e) => { if (onCards(e)) hands.moved = Date.now(); }, true);
document.addEventListener("keydown", (e) => {
  if (!onCards(e)) return;
  // Typing in a field holds longer; Space or Enter on a card's button holds like a click.
  if (e.target.tagName === "TEXTAREA" || e.target.tagName === "INPUT") hands.typed = Date.now();
  else hands.moved = Date.now();
}, true);

// ---------- routing ----------

function parseRoute() {
  const parts = location.hash.replace(/^#\/?/, "").split("/").map(decodeURIComponent);
  if (parts[0] === "records") return { view: "records", name: null };
  if (parts[0] === "p" && parts[1] && parts[2] === "records") return { view: "records", name: parts[1] };
  if (parts[0] === "p" && parts[1] && parts[2] === "settings") return { view: "settings", name: parts[1] };
  if (parts[0] === "p" && parts[1]) {
    const tab = parts[2] === "timeline" ? "timeline" : "board";
    const at = tab === "timeline" ? 3 : 2;
    return { view: "project", name: parts[1], tab, task: parts[at] === "t" ? parts[at + 1] : null };
  }
  return { view: "projects" };
}
const projectHref = (name) => `#/p/${enc(name)}`;
const settingsHref = (name) => `${projectHref(name)}/settings`;
const recordsHref = (name) => `${projectHref(name)}/records`;
/** The open project view's own address: the board or the Timeline. */
const viewHref = (name) => (S.route.tab === "timeline" ? tlHref(name) : projectHref(name));
const taskHref = (name, id) => `${viewHref(name)}/t/${enc(id)}`;
function openTask(id) { location.hash = taskHref(S.name, id); }

function resetProject(name) {
  closeStream();
  clearDrag();
  tlUnmount();
  S.tab = null;
  S.name = name;
  S.state = null;
  S.events = [];
  S.lastId = 0;
  S.filter = { task: "", agent: "", kind: "" };
  S.ui = { open: {}, text: {}, busy: {}, msg: {}, approved: {} };
  S.timeline = null;
  S.approvePlans = false;
  S.deliveries = [];
}

async function onRoute() {
  S.route = parseRoute();
  if (S.route.view !== "project" || S.route.name !== S.name) clearDrag();
  if (S.route.view !== "project") { tlUnmount(); S.tab = null; }
  if (S.route.view === "projects") {
    closeStream();
    S.name = null;
    S.state = null;
    S.mode = null;
    await loadProjects();
    renderProjects();
  } else if (S.route.view === "records") {
    closeStream();
    if (S.route.name !== S.name) resetProject(S.route.name);
    S.state = null;
    S.mode = "records";
    renderHeader();
    loadProjects().then(renderHeader);
    put($("main"), recordsPage(S.route.name));
  } else if (S.route.view === "settings") {
    if (S.route.name !== S.name) resetProject(S.route.name);
    closeStream();
    S.mode = "settings";
    renderHeader();
    loadProjects().then(renderHeader);
    await loadSettings();
  } else if (S.route.name !== S.name || S.mode !== "project") {
    if (S.route.name !== S.name) resetProject(S.route.name);
    S.mode = "project";
    S.tab = S.route.tab;
    buildProjectSkeleton();
    loadProjects().then(renderHeader);
    await refresh();
    openStream();
  } else if (S.route.tab !== S.tab) {
    // Between the board and the Timeline: the same state and stream, another page.
    clearDrag();
    S.tab = S.route.tab;
    buildProjectSkeleton();
    renderProject();
  }
  if (S.route.view === "project" && S.route.task && (!S.timeline || S.timeline.task !== S.route.task)) {
    loadTimeline(S.route.task);
  }
  renderDrawer();
}

// ---------- data ----------

async function loadProjects() {
  try {
    S.projects = await getJSON("/api/projects");
    banner(null);
  } catch (e) {
    banner(`Can't reach hived: ${e.message}`);
  }
}

async function refresh() {
  const name = S.name;
  if (!name || S.mode !== "project") return;
  // Only the latest refresh may write: an older one finishing late would bring back old state.
  const seq = (S.refreshSeq = (S.refreshSeq || 0) + 1);
  const stale = () => name !== S.name || seq !== S.refreshSeq;
  try {
    const st = await getJSON(`/api/projects/${enc(name)}`);
    if (stale()) return;
    // Plan approval is offered only when the project asks for it; hive.toml is read only
    // while some task is in spec.
    const approve = st.tasks.some((t) => t.stage === "spec") && (await approvePlans(name));
    if (stale()) return;
    // Actions still waiting for a session to take them (T17); an older hived has no route.
    const deliveries = await getJSON(`/api/projects/${enc(name)}/deliveries`).catch(() => []);
    if (stale()) return;
    S.state = st;
    S.deliveries = Array.isArray(deliveries) ? deliveries : [];
    S.approvePlans = approve;
    mergeEvents(st.events, false);
    banner(null);
  } catch (e) {
    if (stale()) return;
    banner(e.status === 404 ? `No project “${name}” in hived.` : `Can't reach hived: ${e.message}`);
  }
  whenIdle(renderProject);
}

function scheduleRefresh() {
  clearTimeout(S.refreshTimer);
  S.refreshTimer = setTimeout(refresh, 250);
}

/** Adds events by id, oldest first; returns the ones that were new. */
function mergeEvents(list, fresh) {
  const have = new Set(S.events.map((e) => e.id));
  const added = list.filter((e) => e.id != null && !have.has(e.id));
  if (!added.length) return added;
  for (const e of added) { e._fresh = fresh; S.events.push(e); }
  S.events.sort((a, b) => a.id - b.id);
  if (S.events.length > MAX_EVENTS) S.events.splice(0, S.events.length - MAX_EVENTS);
  S.lastId = Math.max(S.lastId, ...added.map((e) => e.id));
  return added;
}

// hived sends a `: ping` every 5 s on a quiet stream (T2). EventSource hides comments, so the
// stream is read with fetch: 15 s with no event or ping means it is dead (a sleeping laptop, a
// hung hived), and it is dropped and opened again from `after=` the last event.
const QUIET_MS = 15000;
const RETRY_MIN = 1000;
const RETRY_MAX = 30000;

function openStream() {
  if (S.es) S.es.abort();
  S.es = null;
  clearTimeout(S.retryTimer);
  if (!S.state) return;
  const name = S.name;
  const ctl = new AbortController();
  S.es = ctl;
  let quiet = null;
  let ended = false;
  const drop = () => {
    if (ended) return;
    ended = true;
    clearTimeout(quiet);
    ctl.abort();
    if (S.es === ctl) { S.es = null; reconnect(name); }
  };
  const alive = () => { clearTimeout(quiet); quiet = setTimeout(drop, QUIET_MS); };
  alive();
  fetch(`/api/projects/${enc(name)}/stream?after=${S.lastId}`, {
    signal: ctl.signal,
    headers: { accept: "text/event-stream" },
  }).then(async (res) => {
    if (S.es !== ctl) return;
    if (res.status >= 400 && res.status < 500) {
      // hived said no (no such project, say): retrying won't help, so show why and stop.
      ended = true;
      clearTimeout(quiet);
      S.es = null;
      showStale(false);
      setLive("off");
      let msg = `${res.status}`;
      try { msg = (await res.json()).error || msg; } catch (_) { /* not JSON */ }
      banner(`Live updates stopped: ${msg}`);
      return;
    }
    if (!res.ok || !res.body) throw new Error(`${res.status}`);
    setLive("live");
    showStale(false);
    // What changed between the refresh and the stream opening comes in by the stream, but a
    // reconnect after a failed refresh may still hold old state.
    scheduleRefresh();
    tlCatchUp();
    const reader = res.body.getReader();
    const dec = new TextDecoder();
    let buf = "";
    for (;;) {
      const { value, done } = await reader.read();
      if (done || S.es !== ctl) break;
      alive();
      // Backoff starts over only once the stream has brought something, not on headers alone.
      S.retryMs = RETRY_MIN;
      buf += dec.decode(value, { stream: true });
      // A `\r` at the end may be half of a `\r\n` split across pieces: keep it for the next one.
      const cut = buf.endsWith("\r") ? buf.length - 1 : buf.length;
      const blocks = buf.slice(0, cut).replace(/\r\n?/g, "\n").split("\n\n");
      buf = blocks.pop() + buf.slice(cut);
      const evs = [];
      for (const block of blocks) {
        const data = block.split("\n").filter((l) => l.startsWith("data:")).map((l) => l.slice(5).replace(/^ /, ""));
        if (!data.length) continue; // a `: ping`
        try { evs.push(JSON.parse(data.join("\n"))); } catch (_) { /* not JSON */ }
      }
      // The stop gates' queue changed (T20): no event to log, just read the project again.
      if (evs.some((e) => e.kind === "gate.queue")) scheduleRefresh();
      tlStream(evs);
      if (evs.length && mergeEvents(evs, true).length) {
        renderLog();
        whenIdle(renderDrawer);
        scheduleRefresh();
      }
    }
    drop();
  }).catch(drop);
}

/** The stream ended or went quiet: hide the board, say so, and try again with backoff. */
function reconnect(name) {
  if (name !== S.name || S.mode !== "project") return;
  setLive("wait");
  showStale(true);
  const wait = S.retryMs || RETRY_MIN;
  S.retryMs = Math.min(RETRY_MAX, wait * 2);
  clearTimeout(S.retryTimer);
  S.retryTimer = setTimeout(async () => {
    if (name !== S.name || S.mode !== "project") return;
    await refresh();
    if (name === S.name && S.mode === "project" && !S.es) openStream();
  }, wait);
}

function isStale() { return !!$("main")?.dataset.stale; }

/** While reconnecting the board may be out of date: show "reconnecting…" in its place. */
function showStale(on) {
  const main = $("main");
  if (!main) return;
  const was = isStale();
  main.hidden = on;
  if (on) main.dataset.stale = "1";
  else delete main.dataset.stale;
  renderPauseCtl();   // its button is off while the paused state may be out of date
  if (on) {
    tlPause();
    tlHideTip();
    if (S.drag) cancelDrag("Lost the connection; nothing was sent.");
    if (S.dq) {
      // Its state may be out of date by the time hived answers again: ask again then.
      S.ui.msg[`drag:${S.dq.id}`] = { ok: false, text: "Lost the connection; nothing was sent. Drop it again." };
      S.dq = null;
    }
    $("drawer").hidden = true;
    $("scrim").hidden = true;
    banner("reconnecting…");
  } else if (was) {
    banner(null);
    keepFocus(renderDrawer);
  }
}

function closeStream() {
  if (S.es) S.es.abort();
  S.es = null;
  clearTimeout(S.retryTimer);
  S.retryMs = RETRY_MIN;
  showStale(false);
  setLive("off");
}

/** The open task's whole timeline from the events route, a page of up to 1000 at a time. */
async function loadTimeline(id) {
  const name = S.name;
  const tl = { task: id, events: [], loading: true, error: null };
  S.timeline = tl;
  try {
    let after = 0;
    for (let page = 0; page < 10; page++) {
      const q = `task=${enc(id)}&limit=1000${page ? `&after=${after}` : ""}`;
      const evs = await getJSON(`/api/projects/${enc(name)}/events?${q}`);
      if (S.timeline !== tl) return;
      tl.events.push(...evs);
      if (evs.length < 1000) break;
      after = evs[evs.length - 1].id;
    }
  } catch (e) {
    if (S.timeline !== tl) return;
    tl.error = e.status === 404 && /^404/.test(e.message) ? "this hived has no events route yet" : e.message;
  }
  tl.loading = false;
  keepFocus(renderDrawer);
}

// ---------- derived ----------

const tasksById = () => new Map((S.state?.tasks || []).map((t) => [t.id, t]));
const eventsFor = (id) => S.events.filter((e) => e.task === id);
/** The task's events: the full timeline merged with live ones, oldest first. */
function timelineFor(id) {
  const live = eventsFor(id);
  if (!S.timeline || S.timeline.task !== id || !S.timeline.events.length) return live;
  const byId = new Map(S.timeline.events.map((e) => [e.id, e]));
  for (const e of live) byId.set(e.id, e);
  return [...byId.values()].sort((a, b) => a.id - b.id);
}
function lastOf(id, kind) {
  for (let i = S.events.length - 1; i >= 0; i--) {
    const e = S.events[i];
    if (e.task === id && e.kind === kind) return e;
  }
  return null;
}
const findings = (id) => eventsFor(id).filter((e) => e.kind === "review.finding");
const agentOn = (id) => (S.state?.agents || []).find((a) => a.task === id);
const needFor = (id) => (S.state?.needs_you || []).find((x) => x.task === id);
const questionsFor = (id) => (S.state?.open_questions || []).filter((q) => q.task === id);
const taskPath = (id, what) => `/api/projects/${enc(S.name)}/tasks/${enc(id)}/${what}`;

function summary(e) {
  const d = e.data || {};
  switch (e.kind) {
    case "task.stage": return `${STAGE_LABEL[d.from] || d.from} → ${STAGE_LABEL[d.to] || d.to}${d.reason ? ` · ${d.reason}` : ""}`;
    case "task.claim": return `claimed${e.agent ? ` by ${e.agent}` : ""}${e.branch ? ` on ${e.branch}` : ""}`;
    case "task.release": return "released";
    case "task.tick": return `${d.done === false ? "unticked" : "ticked"} ${d.text || `item ${d.item}`}${d.by === "organiser" && !d.unverified ? " (checked by organiser)" : ""}`;
    case "task.files": return d.unverified ? "a posted file grant, not hived's own" : Array.isArray(d.removed) ? `files taken back: ${d.removed.join(", ")} · ${d.why}` : `files added: ${Array.isArray(d.added) ? d.added.join(", ") : "?"} · ${d.why}`;
    case "gate.run": {
      const gaveUp = d.result === "fail" && d.attempt > d.max;
      return `gate ${d.result}${gaveUp ? ", gave up" : ""} · attempt ${d.attempt} of ${d.max} · ${Math.round(d.seconds)}s`;
    }
    case "review.finding": return `${d.severity} · ${d.file}: ${d.summary}`;
    case "question.open": return `${d.id} asked: ${d.text}`;
    case "question.answered": return `${d.id} answered: ${d.text}`;
    case "needs-you": return `needs you: ${REASON_LABEL[d.reason] || d.reason}`;
    case "merge.approved": return `merge approved${d.note ? `: ${d.note}` : ""}`;
    case "settings.changed": return `settings changed: ${(d.keys || []).join(", ")}`;
    case "agent.start": return `${d.role} started${d.model ? ` (${d.model})` : ""}`;
    case "agent.stop": return `${d.role} stopped`;
    case "session.start": return `session started${d.source ? ` (${d.source})` : ""}${d.model ? ` · ${d.model}` : ""}`;
    case "session.end": return `session ended${d.reason ? ` (${d.reason})` : ""}`;
    case "start.requested": return "asked the organiser to start it";
    case "task.added": return `added: ${d.title || ""}`;
    case "task.edited": return `edited ${(d.fields || []).map((f) => f.replace("_", "-")).join(", ")}`;
    case "task.removed": return `removed: ${d.title || ""}`;
    case "rules.changed": return `board rules changed (${plural(d.count ?? 0, "rule")})`;
    case "organiser.decided": return d.unverified ? "a posted decision, not hived's own" : d.action === "pass" ? `organiser passed it to you: ${d.reason || ""}` : `decided by organiser: ${d.action === "settle" ? d.text || "" : decidedWhat(d)} · ${d.reason || ""}`;
    case "decision.returned": return d.unverified ? "a posted send-back, not hived's own" : `decision sent back (${d.action})${d.note ? `: ${d.note}` : ""}`;
    case "tool.use": return d.tool || "tool";
    default: return "";
  }
}
function kindClass(e) {
  if (e.kind === "gate.run") return e.data?.result === "pass" ? "k-gate-pass" : "k-gate-fail";
  if (e.kind === "merge.approved") return "k-gate-pass";
  if (e.kind === "needs-you" || e.kind === "decision.returned") return "k-needs";
  if (e.kind === "organiser.decided") return "k-task";
  if (e.kind.startsWith("task.")) return "k-task";
  if (e.kind === "review.finding") return "k-review";
  if (e.kind.startsWith("question.")) return "k-question";
  if (e.kind.startsWith("agent.")) return "k-agent";
  return "";
}

// ---------- actions ----------

function redraw() {
  keepFocus(() => {
    renderPauseCtl();
    if (S.mode === "project" && $("board")) { renderNeeds(); renderDecided(); renderBoard(); }
    renderDrawer();
  });
}

/** Sends one action; `done` is the message shown when it worked. */
async function act(key, done, method, url, body) {
  if (S.ui.busy[key]) return;
  S.ui.busy[key] = true;
  delete S.ui.msg[key];
  redraw();
  try {
    await send(method, url, body);
    S.ui.msg[key] = { ok: true, text: done };
    // Remember a successful approve until the task leaves needs-you (Send back stays hidden meanwhile).
    const am = /^(?:need|drawer):(T\d+):approve$/.exec(key);
    if (am) S.ui.approved[am[1]] = true;
    delete S.ui.open[key];
    delete S.ui.text[key];
    scheduleRefresh();
    // The item often goes away once the change lands; then say it in a toast instead.
    setTimeout(() => whenIdle(() => {
      if (!document.querySelector(`[data-msg="${CSS.escape(key)}"]`)) toast(done);
    }), 700);
    setTimeout(() => {
      if (S.ui.msg[key] && S.ui.msg[key].text === done) { delete S.ui.msg[key]; whenIdle(redraw); }
    }, 6000);
  } catch (e) {
    S.ui.msg[key] = { ok: false, text: errText(e) };
  } finally {
    delete S.ui.busy[key];
    // While the person aims at the next button or types, the result waits (its button says
    // "Sending…" a moment longer) rather than moving things under them. Errors show at once.
    if (S.ui.msg[key]?.ok) whenIdle(redraw);
    else redraw();
  }
}

function actMsg(key) {
  const m = S.ui.msg[key];
  if (!m) return null;
  return h("div", { class: `act-msg ${m.ok ? "ok" : "bad"}`, role: m.ok ? "status" : "alert", "data-msg": key }, m.ok ? `✓ ${m.text}` : m.text);
}

let toastTimer = null;
function toast(text) {
  let el = $("toast");
  if (!el) {
    el = h("div", { id: "toast", class: "toast", role: "status" });
    document.body.append(el);
  }
  el.textContent = `✓ ${text}`;
  el.classList.add("on");
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => el.classList.remove("on"), 3500);
}

/**
 * A button that opens a small inline form (or, with `always`, just the form): an optional
 * text field, a confirm button and Cancel. `run(text)` sends the action.
 */
function formAction(key, o) {
  const busy = !!S.ui.busy[key];
  const open = o.always || S.ui.open[key];
  if (!open) {
    return h("div", { class: "act" },
      h("button", {
        class: `btn ${o.openCls ?? o.cls ?? ""}`, type: "button", "data-fk": key, title: o.title, style: o.openStyle,
        onclick: (ev) => { ev.stopPropagation(); S.ui.open[key] = true; delete S.ui.msg[key]; redraw(); focusField(key); },
      }, o.label),
      actMsg(key));
  }
  const text = S.ui.text[key] || "";
  const submit = () => {
    // Read the field itself: a value set without an input event (autofill, scripts) still counts.
    const el = document.querySelector(`[data-fk="${CSS.escape(`${key}:text`)}"]`);
    if (el && typeof el.value === "string" && el.value !== (S.ui.text[key] || "")) S.ui.text[key] = el.value;
    const v = (S.ui.text[key] || "").trim();
    if (o.required && !v) {
      S.ui.msg[key] = { ok: false, text: o.required };
      redraw();
      focusField(key);
      return;
    }
    o.run(v);
  };
  const cancel = () => { delete S.ui.open[key]; delete S.ui.text[key]; delete S.ui.msg[key]; if (o.onCancel) o.onCancel(); redraw(); };
  const fieldAttrs = {
    class: "act-field", "data-fk": `${key}:text`, placeholder: o.placeholder, "aria-label": o.placeholder || o.label,
    value: text, disabled: busy,
    oninput: (ev) => { S.ui.text[key] = ev.target.value; },
    onchange: (ev) => { S.ui.text[key] = ev.target.value; },
    onkeydown: (ev) => {
      if (ev.key === "Escape" && (!o.always || o.cancelable)) { ev.stopPropagation(); cancel(); }
      if (ev.key === "Enter" && (o.field !== "textarea" || ev.metaKey || ev.ctrlKey)) { ev.preventDefault(); submit(); }
    },
    onclick: (ev) => ev.stopPropagation(),
  };
  return h("div", { class: "act-form", onclick: (ev) => ev.stopPropagation() },
    o.prompt ? h("div", { class: "act-prompt" }, o.prompt) : null,
    o.field === "textarea" ? h("textarea", { ...fieldAttrs, rows: 2 })
      : o.field ? h("input", { ...fieldAttrs, type: "text" }) : null,
    h("div", { class: "act-row" },
      h("button", { class: `btn primary ${o.cls || ""}`, type: "button", disabled: busy || o.disabled, "data-fk": `${key}:go`, onclick: submit },
        busy ? (o.busyLabel || "Sending…") : o.confirm),
      o.always && !o.cancelable ? null : h("button", { class: "btn quiet", type: "button", disabled: busy, onclick: cancel }, "Cancel"),
      o.field === "textarea" && !busy ? h("span", { class: "hint" }, "⌘↵ to send") : null),
    actMsg(key));
}
function focusField(key) {
  requestAnimationFrame(() => {
    const el = document.querySelector(`[data-fk="${CSS.escape(`${key}:text`)}"]`) ||
      document.querySelector(`[data-fk="${CSS.escape(`${key}:go`)}"]`);
    if (el) el.focus();
  });
}

const APPROVED_LINE = "Approved, waiting for the organiser to merge";

/** The approved line; until the organiser session has taken the approval, it says so (T17). */
function approvedLine(t) {
  return waitingFor(t.id).some((d) => d.kind === "merge.approved")
    ? "Approved, waiting for the organiser session to pick it up"
    : APPROVED_LINE;
}
function approveAction(where, t) {
  if (t.approved) return h("span", { class: "approved-note", style: "color: var(--ok); white-space: normal" }, approvedLine(t));
  const key = `${where}:${t.id}:approve`;
  return formAction(key, {
    label: "Approve merge", cls: "go", field: "input", placeholder: "Note for the merge (optional)", confirm: "Approve",
    run: (note) => act(key, "Approved", "POST", taskPath(t.id, "approve"), note ? { note } : {}),
  });
}
/** Approves a task waiting in `spec` for plan approval (only with `[workflow] approve_plans = "yes"`): moves it to planned. */
function planAction(where, t) {
  if (t.stage !== "spec" || !S.approvePlans) return null;
  const key = `${where}:${t.id}:plan`;
  return formAction(key, {
    label: "Approve plan", cls: "go", title: "Move it to planned, so it can start",
    prompt: `Approve ${t.id}? It moves to planned and can start once its dependencies are done.`,
    confirm: "Approve",
    run: () => act(key, "Approved; now planned", "POST", taskPath(t.id, "move"), { to: "planned", reason: "plan approved" }),
  });
}
function sendBackAction(where, t, opts = {}) {
  if (!BACK_FROM.has(t.stage)) return null;
  // Once the merge is approved there is nothing to send back: the organiser merges it next.
  if (t.stage === "needs-you" && t.approved) return null;
  // Approved here and the task still waits in needs-you: keep it hidden until the stage changes.
  if (t.stage !== "needs-you") delete S.ui.approved[t.id];
  else if (S.ui.approved[t.id]) return null;
  // Hide it while an approve for this task is in flight or has just worked (the card is about to change).
  for (const w of ["need", "drawer"]) {
    const ak = `${w}:${t.id}:approve`;
    if (S.ui.busy[ak] || (S.ui.msg[ak] && S.ui.msg[ak].ok)) return null;
  }
  const key = `${where}:${t.id}:back`;
  return formAction(key, {
    label: opts.label || "Send back", openCls: "quiet", openStyle: "font-size: 0.85em; text-decoration: underline",
    field: "input", placeholder: "what's wrong? (optional)", confirm: "Send back to building",
    run: (reason) => act(key, "Sent back to building", "POST", taskPath(t.id, "move"), reason ? { to: "building", reason } : { to: "building" }),
  });
}
function releaseAction(where, t) {
  if (t.stage !== "building" || !t.claim) return null;
  const key = `${where}:${t.id}:release`;
  return formAction(key, {
    label: "Release", title: "End the agent's claim and put the task back in planned",
    prompt: `Release ${t.id}? ${t.claim.agent}'s claim ends and the task goes back to planned.`,
    confirm: "Release", cls: "warn",
    run: () => act(key, "Released", "POST", taskPath(t.id, "release")),
  });
}
/**
 * A question's `context`: lines starting "- " are the short options (one answer each), the
 * rest is the link or note. "- Yes: merge it now" is the button "Yes: merge it now".
 */
function parseContext(context) {
  const options = [];
  const rest = [];
  for (const line of String(context || "").split(/\r?\n/)) {
    const m = /^\s*-\s+(\S.*?)\s*$/.exec(line);
    if (m) options.push(m[1]);
    else if (line.trim()) rest.push(line.trim());
  }
  return { options, rest: rest.join("\n") };
}
function optionButtons(where, q) {
  const { options } = parseContext(q.context);
  if (!options.length) return null;
  return h("div", null,
    h("div", { class: "acts options" }, options.map((o, i) => {
      const key = `${where}:${q.id}:opt:${i + 1}`;
      return h("button", {
        class: "btn", type: "button", "data-fk": key, disabled: !!S.ui.busy[key],
        onclick: (ev) => { ev.stopPropagation(); act(key, `Answered ${q.id}`, "POST", `/api/projects/${enc(S.name)}/questions/${enc(q.id)}/answer`, { text: o }); },
      }, o);
    })),
    options.map((o, i) => actMsg(`${where}:${q.id}:opt:${i + 1}`)));
}
function answerAction(where, q) {
  const key = `${where}:${q.id}:answer`;
  return formAction(key, {
    always: true, field: "textarea", placeholder: `Answer ${q.id}`, confirm: "Answer",
    required: "Write an answer first.",
    run: (text) => act(key, `Answered ${q.id}`, "POST", `/api/projects/${enc(S.name)}/questions/${enc(q.id)}/answer`, { text }),
  });
}
/** A manual check on a needs-you card: its text in full, and Yes (it works: tick it). */
function yesRow(t, c, i) {
  const key = `need:${t.id}:tick:${i + 1}`;
  const busy = !!S.ui.busy[key];
  return h("li", { class: c.done ? "done" : "" },
    h("div", { class: "text", style: "white-space: pre-wrap" }, c.text.replace(/^Manual check:\s*/i, "")),
    c.done ? null : h("button", {
      class: "btn primary go", type: "button", "data-fk": key, disabled: busy,
      onclick: (ev) => { ev.stopPropagation(); act(key, "Ticked", "POST", taskPath(t.id, "tick"), { item: i + 1, done: true }); },
    }, busy ? "Sending…" : "Yes"),
    actMsg(key));
}
/** One done-when item as a checkbox that ticks or unticks it. */
function tickBox(where, t, c, i) {
  const key = `${where}:${t.id}:tick:${i + 1}`;
  const busy = !!S.ui.busy[key];
  return h("li", { class: c.done ? "done" : "" },
    h("label", { class: "tick" },
      h("input", {
        type: "checkbox", checked: busy ? !c.done : c.done, disabled: busy, "data-fk": key,
        onchange: (ev) => act(key, ev.target.checked ? "Ticked" : "Unticked", "POST", taskPath(t.id, "tick"), { item: i + 1, done: ev.target.checked }),
      }),
      h("span", { class: "text", style: "white-space: pre-wrap" }, c.text.replace(/^Manual check:\s*/i, "")),
      where === "drawer" && !c.done ? h("span", { class: "badge warn" }, "you") : null),
    actMsg(key));
}

// ---------- header ----------

/** The pause switch (T14): a "Paused" badge while paused, and the Pause / Resume button. */
function renderPauseCtl() {
  const box = $("pausectl");
  if (!box || !S.state) return;
  const p = S.state.paused;
  const key = "pause";
  const busy = !!S.ui.busy[key];
  const m = S.ui.msg[key];
  box.replaceChildren(...[
    S.state.conveyor?.on ? h("span", { class: `badge ${p ? "warn" : "ok"}`, title: AUTONOMY_TITLE[autonomyOf()] },
      `conveyor on · ${autonomyOf()}${p ? ", paused" : ""}`) : null,
    p ? h("span", { class: "badge warn", title: `Paused by ${p.by}: gates skip on_stop, build and organise start nothing` },
      `Paused${p.since ? ` since ${p.since.replace("T", " ").replace(/:\d\dZ$/, "Z")}` : ""}`) : null,
    h("button", {
      class: "btn", type: "button", "data-fk": "pause:btn", disabled: busy || isStale(),
      title: p ? "Turn the stop gates back on" : "Skip the stop gates, and start no builds, until resumed",
      onclick: () => act(key, p ? "Resumed" : "Paused", "POST",
        `/api/projects/${enc(S.name)}/${p ? "resume" : "pause"}`, { by: "dashboard" }),
    }, busy ? "Sending…" : p ? "Resume" : "Pause"),
    m && !m.ok ? h("span", { class: "act-msg bad", role: "alert" }, m.text) : null,
  ].filter(Boolean));
}

function renderHeader() {
  const crumb = $("crumb");
  crumb.replaceChildren();
  const sum = $("summary");
  sum.replaceChildren();
  const inProject = S.route.view === "project" || S.route.view === "settings" || (S.route.view === "records" && !!S.name);
  $("live").hidden = S.route.view !== "project";
  if (!inProject) {
    document.title = "hive";
    return;
  }
  const names = S.projects.map((p) => p.name);
  if (!names.includes(S.name)) names.push(S.name);
  const settings = S.route.view === "settings";
  const tab = settings ? "settings" : S.route.view === "records" ? "records" : S.route.tab;
  const link = (key, href, label) => h("a", { href, class: tab === key ? "on" : "", "aria-current": tab === key ? "page" : null }, label);
  crumb.append(
    h("span", { class: "faint" }, "/"),
    h("select", {
      "aria-label": "Project",
      onchange: (ev) => { location.hash = (settings ? settingsHref : tab === "records" ? recordsHref : viewHref)(ev.target.value); },
    }, names.map((n) => h("option", { value: n, selected: n === S.name }, n))),
    h("nav", { class: "tabs", "aria-label": "Views" },
      link("board", projectHref(S.name), "Board"),
      link("timeline", tlHref(S.name), "Timeline"),
      link("records", recordsHref(S.name), "Records"),
      link("settings", settingsHref(S.name), "Settings")),
  );
  document.title = `${S.name}${tab === "board" ? "" : ` ${tab}`} · hive`;
  if (settings || !S.state) return;
  const agents = S.state.agents.length;
  const needs = needsSplit().yours.length;
  if (S.state.paused) document.title = `⏸ ${document.title}`;
  sum.append(
    h("span", { id: "pausectl", class: "pausectl", style: "display:inline-flex;gap:8px;align-items:center;margin-right:12px" }),
    h("b", null, String(agents)), ` ${agents === 1 ? "agent" : "agents"} active · `,
    needs
      ? h("span", { class: "needs-count" }, h("b", { class: "needs-count" }, String(needs)), ` need${needs === 1 ? "s" : ""} you`)
      : "nothing needs you",
  );
  renderPauseCtl();
}

// ---------- projects view ----------

function stageBar(counts) {
  const total = STAGES.reduce((n, s) => n + (counts[s] || 0), 0);
  return h("div", null,
    h("div", { class: "stagebar", role: "img", "aria-label": STAGES.map((s) => `${STAGE_LABEL[s]} ${counts[s] || 0}`).join(", ") },
      total ? STAGES.filter((s) => counts[s]).map((s) =>
        h("span", { dataset: { stage: s }, style: `width:${(100 * counts[s]) / total}%;background:var(--stage)` })) : null),
    h("div", { class: "legend" },
      STAGES.filter((s) => counts[s]).map((s) =>
        h("span", { dataset: { stage: s } }, h("i", { style: "background:var(--stage)" }), `${STAGE_LABEL[s]} ${counts[s]}`))),
  );
}

function renderProjects() {
  renderHeader();
  const main = $("main");
  if (!S.projects.length) {
    main.replaceChildren(h("div", { class: "empty-state" },
      h("p", null, "No hive projects yet."),
      h("p", { class: "faint" }, "A project appears here once a session in a folder with hive.toml talks to hived.")));
    return;
  }
  main.replaceChildren(
    h("h2", null, "Projects"),
    h("div", { class: "projects" },
      S.projects.map((p) => h("a", { class: "project-card", href: projectHref(p.name) },
        h("div", { class: "name" }, p.name),
        h("div", { class: "root" }, p.root),
        h("div", { class: "stats" },
          plural(p.agents_active, "agent"), " active · ",
          p.needs_you ? h("span", { class: "needs-count" }, `${p.needs_you} need${p.needs_you === 1 ? "s" : ""} you`) : "nothing needs you"),
        stageBar(p.counts)))),
  );
}

// ---------- project view ----------

function buildProjectSkeleton() {
  if (S.tab === "timeline") { tlMount(); return; }
  tlUnmount();
  $("main").replaceChildren(
    h("section", { id: "needs", class: "needs calm", "aria-label": "Needs you" }),
    h("section", { id: "decided", class: "panel decided", "aria-label": "Decided by organiser", hidden: true }),
    h("section", { "aria-label": "Board" },
      h("div", { class: "board-head" },
        h("h2", null, "Board"),
        h("button", { class: "btn", type: "button", id: "new-task", onclick: () => openTaskForm(null) }, "New task"),
        h("button", { class: "btn quiet", type: "button", id: "edit-rules", onclick: openRulesForm }, "Rules")),
      h("div", { id: "board", class: "board" })),
    h("div", { class: "lower" },
      h("section", { class: "panel", "aria-label": "Agents" }, h("h2", null, "Agents"), h("div", { id: "agents" })),
      h("section", { class: "panel", "aria-label": "Event log" },
        h("div", { class: "log-head" },
          h("h2", null, "Event log"),
          h("select", { id: "f-task", "aria-label": "Filter by task", onchange: (e) => { S.filter.task = e.target.value; renderLog(); } }),
          h("select", { id: "f-agent", "aria-label": "Filter by agent", onchange: (e) => { S.filter.agent = e.target.value; renderLog(); } }),
          h("select", { id: "f-kind", "aria-label": "Filter by kind", onchange: (e) => { S.filter.kind = e.target.value; renderLog(); } })),
        h("ol", { id: "log", class: "log", reversed: true }))),
  );
}

function renderProject() {
  renderHeader();
  // The Timeline redraws itself, at most once a second, however often the state is read.
  if (S.mode === "project" && S.tl) { tlSchedule(); keepFocus(renderDrawer); return; }
  if (S.mode !== "project" || !$("board")) return;
  keepFocus(() => {
    renderNeeds();
    renderDecided();
    renderBoard();
    renderAgents();
    renderLog();
    renderDrawer();
  });
}

const questionFor = (n) => (n.question ? (S.state?.open_questions || []).find((x) => x.id === n.question) : null);

/**
 * The line under a needs-you item's title, or null when it would only say again what the item
 * shows: the bare reason ("merge" under Merge), the question (shown with its answer form), or
 * a manual check's text (shown as its own row with Yes).
 */
function needDetail(n, t) {
  const d = (n.detail || "").trim();
  if (!d) return null;
  const bare = d.toLowerCase().replace(/[.:!]+$/, "");
  if (bare === n.reason || bare === (REASON_LABEL[n.reason] || "").toLowerCase()) return null;
  const q = questionFor(n);
  if (q && q.text && (d === q.text.trim() || d === `${q.id}: ${q.text}`.trim())) return null;
  if (n.reason === "manual-check" && t) {
    // The checks show as rows: hide a detail made only of their text ("check by hand: <item>"),
    // or hived's "N manual check(s) to tick", but keep a note that says something more.
    const checks = t.done_when.filter((c) => c.manual).map((c) => c.text.replace(/^Manual check:\s*/i, "").trim());
    let rest = d.replace(/^(?:check by hand|manual checks?)\s*:\s*/i, "");
    for (const c of checks) if (c) rest = rest.split(c).join("");
    if (checks.length && (/^\d+ manual check/.test(d) || !/[\p{L}\p{N}]/u.test(rest))) return null;
  }
  return d;
}

/** What you can do about one needs-you item, right on it. */
function needActions(n, t) {
  const out = [];
  const q = questionFor(n);
  if (q) {
    if (q.text) out.push(h("div", { class: "question" }, q.text));
    const pc = parseContext(q.context);
    if (pc.rest) out.push(h("div", { class: "faint small" }, "More: ", /^https?:\/\/\S+$/.test(pc.rest) ? h("a", { href: pc.rest, target: "_blank", rel: "noopener" }, pc.rest) : h("span", { class: "mono", style: "white-space: pre-wrap" }, pc.rest)));
    out.push(optionButtons("need", q));
    out.push(answerAction("need", q));
  }
  if (!t) return out;
  if (n.reason === "manual-check") {
    const items = t.done_when.map((c, i) => [c, i]).filter(([c]) => c.manual);
    const shown = items.filter(([c, i]) => !c.done || S.ui.busy[`need:${t.id}:tick:${i + 1}`] || S.ui.msg[`need:${t.id}:tick:${i + 1}`]);
    if (shown.length) out.push(h("ul", { class: "checks" }, shown.map(([c, i]) => yesRow(t, c, i))));
    else if (items.length) out.push(h("div", { class: "muted small" }, "All manual checks ticked."));
  }
  const row = [];
  if (t.stage === "needs-you" && (n.reason === "merge" || t.approved)) row.push(approveAction("need", t));
  if (n.reason === "permission") row.push(h("span", { class: "muted small" }, "Answer the prompt in the Claude app."));
  if (n.reason !== "answer" || !q) row.push(sendBackAction("need", t, n.reason === "manual-check" ? { label: "No, send back" } : {}));
  if (row.filter(Boolean).length) out.push(h("div", { class: "acts" }, row));
  return out;
}

/** Needs-you items: yours, and those the organiser has first (conveyor mode). */
function needsSplit() {
  const first = new Set(S.state?.conveyor?.with_organiser || []);
  const yours = [], organiser = [];
  for (const n of S.state?.needs_you || []) (first.has(n.question ?? n.task) ? organiser : yours).push(n);
  return { yours, organiser };
}

/** `yours`: one the person must settle, so it says why when the setting is what stops it. */
function needCard(n, byId, yours) {
  const t = n.task ? byId.get(n.task) : null;
  const what = t ? `${t.id} ${t.title}` : n.task || n.question || "";
  return h("div", { class: "need", dataset: { reason: n.reason }, ...(t ? dragAttrs(t) : {}) },
    t ? grip(t) : null,
    h("div", { class: "row" },
      h("span", { class: "reason" }, REASON_LABEL[n.reason] || n.reason),
      n.task
        ? h("button", { class: "what link", type: "button", title: `Open ${n.task}`, onclick: () => openTask(n.task) }, what)
        : h("span", { class: "what" }, what),
      h("span", { class: "age", title: n.since }, ago(n.since))),
    needDetail(n, t) ? h("div", { class: "detail" }, needDetail(n, t)) : null,
    yours && whyAsked(t) ? h("div", { class: "detail why-asked" }, whyAsked(t)) : null,
    needActions(n, t),
    t && S.dq?.id !== t.id ? actMsg(`drag:${t.id}`) : null);
}

function renderNeeds() {
  const el = $("needs");
  const { yours, organiser } = needsSplit();
  const byId = tasksById();
  const grid = (items, own) => h("div", { class: "needs-items" }, items.map((n) => needCard(n, byId, own)));
  el.className = yours.length ? "needs" : "needs calm";
  put(el,
    h("h2", null, yours.length ? `Needs you · ${yours.length}` : "✓ Nothing needs you"),
    yours.length ? grid(yours, true) : null,
    organiser.length ? h("div", { class: "with-organiser" },
      h("h3", null, `With the organiser first · ${organiser.length}`),
      grid(organiser)) : null);
}

// ---------- decided by organiser (conveyor mode) ----------

const DECISIONS_SHOWN = 5;

/** What a decision did, in a few words. Its text is untrusted: shown as text only. */
function decidedWhat(d) {
  switch (d.action) {
    case "start": return "started";
    case "merge": return "merged";
    case "answer": return `answered ${d.question || ""}: ${d.text || ""}`;
    case "tick": return `ticked “${String(d.text || "").replace(/^Manual check:\s*/i, "")}” (checked by organiser)`;
    case "settle": return `decided: ${d.text || ""}`;
    case "rate": return `rated ${d.risk || "?"} risk${d.asks ? `, always asks: ${ASKS[d.asks] || d.asks}` : d.was ? ` (was ${d.was})` : ""}`;
    default: return d.action || "";
  }
}

/** One decision, with Send back; `where` keeps its form apart from the other list's. */
function decisionLine(where, d) {
  const key = `${where}:${d.event}:return`;
  return h("li", null,
    h("div", { class: "decided-row" },
      d.task
        ? h("button", { class: "tasklink", type: "button", onclick: () => openTask(d.task) }, d.task)
        : h("span", { class: "mono muted" }, d.question || "project"),
      h("span", { class: "decided-what" }, decidedWhat(d)),
      h("span", { class: "age", title: d.ts }, ago(d.ts))),
    h("div", { class: "faint small" }, d.reason),
    d.returned
      ? h("span", { class: "badge warn" }, "sent back")
      : formAction(key, {
        label: "Send back", openCls: "quiet", openStyle: "font-size: 0.85em; text-decoration: underline",
        field: "input", placeholder: "what's wrong? (optional)", confirm: "Send back",
        run: (note) => act(key, "Sent back", "POST", `/api/projects/${enc(S.name)}/decisions/${enc(d.event)}/return`, note ? { note } : {}),
      }));
}

function renderDecided() {
  const el = $("decided");
  if (!el) return;
  const all = S.state?.conveyor?.decisions || [];
  el.hidden = !all.length;
  if (!all.length) return;
  const shown = S.ui.allDecisions ? all : all.slice(0, DECISIONS_SHOWN);
  put(el,
    h("h2", null, "Decided by organiser"),
    h("ul", { class: "decisions" }, shown.map((d) => decisionLine("decided", d))),
    all.length > shown.length
      ? h("button", { class: "btn quiet", type: "button", "data-fk": "decided:all", onclick: () => { S.ui.allDecisions = true; redraw(); } }, `show all ${all.length}`)
      : null);
}

// ---------- risk and autonomy (T37) ----------

/** Why a task asks whatever the setting (`asks`), in the person's words. */
const ASKS = {
  "data-loss": "possible data loss",
  money: "spending money or API credit",
  outside: "publishing or reaching outside the repo",
  security: "security, permissions or hive's own rules",
  check: "a failing check hive can't fix",
  spec: "a spec too unclear to build",
  "sent-back": "you sent back a decision on it",
  proposed: "a session building another task added it",
};
/** The levels each `[organiser] autonomy` runs unasked, and how that reads. */
const AUTONOMY_ALLOWS = { careful: ["low"], balanced: ["low", "medium"], "hands-off": ["low", "medium", "high"] };
const AUTONOMY_RUNS = { careful: "only low risk", balanced: "only low and medium risk", "hands-off": "every risk level" };
const AUTONOMY_TITLE = {
  careful: "Low-risk tasks start, merge and archive without asking you",
  balanced: "Low and medium risk tasks start, merge and archive without asking you",
  "hands-off": "Tasks of every risk level start, merge and archive without asking you, except what hive always asks about",
};
const autonomyOf = () => {
  const a = S.state?.conveyor?.autonomy;
  return AUTONOMY_ALLOWS[a] ? a : "careful";
};

/** The level, "always asks", or while conveyor is on "not rated yet"; nothing on done tasks. */
function riskBadge(t) {
  if (t.stage === "done") return null;
  if (t.asks) {
    return h("span", { class: "badge warn", title: `Always asks: ${ASKS[t.asks] || t.asks}` }, "always asks");
  }
  if (t.risk) {
    const look = t.risk === "high" ? "warn" : t.risk === "medium" ? "medium" : "plain";
    return h("span", { class: `badge ${look}`, title: t.risk_reason || "" }, `${t.risk} risk`);
  }
  return S.state?.conveyor?.on
    ? h("span", { class: "badge plain", title: "Hive rates it on its next pass" }, "not rated yet")
    : null;
}

/** One line on why hive is asking about this task, when its risk or `asks` is the reason. */
function whyAsked(t) {
  if (!t || !S.state?.conveyor?.on) return null;
  // Its files or its beaten checks: hived says so, since its rating doesn't.
  const own = S.state.conveyor.yours?.[t.id];
  if (own) return `Always asks: ${own}.`;
  if (!t.risk) return null;
  if (t.asks) {
    const words = ASKS[t.asks] || t.asks;
    // The reason hived gives a sent-back or proposed task already starts with the words.
    let more = t.risk_reason || "";
    if (more.startsWith(words)) more = more.slice(words.length).replace(/^:\s*/, "");
    return `Always asks: ${words}.${more ? ` ${more}` : ""}`;
  }
  const a = autonomyOf();
  if (AUTONOMY_ALLOWS[a].includes(t.risk)) return null;
  const reason = String(t.risk_reason || "").replace(/\.+$/, "");
  return `${cap(t.risk)} risk${reason ? `: ${reason}` : ""}. This project is ${a}: ${AUTONOMY_RUNS[a]} runs unasked.`;
}

/** The drawer's Risk row: the level, why, who gave it, and for `asks` the way back. */
function riskFacts(t) {
  const badge = riskBadge(t);
  if (!badge) return false;
  const key = `drawer:${t.id}:unrate`;
  const own = S.state?.conveyor?.yours?.[t.id];
  return ["Risk", badge,
    t.risk ? h("span", { class: "faint small" }, ` ${t.risk_by === "you" ? "set by you" : "rated by hive"}`) : null,
    t.risk_reason ? h("div", { class: "risk-reason" }, t.risk_reason) : null,
    own ? h("div", null, `It asks you whatever the setting: ${own}.`) : null,
    t.asks ? h("div", null, `It asks you whatever the setting: ${ASKS[t.asks] || t.asks}.`) : null,
    t.asks ? h("button", {
      class: "btn quiet", type: "button", "data-fk": key, disabled: !!S.ui.busy[key] || isStale(),
      onclick: () => act(key, "Hive will rate it again", "PATCH", `/api/projects/${enc(S.name)}/tasks/${enc(t.id)}`, { risk: null }),
    }, "Let hive decide again") : null,
    t.asks ? actMsg(key) : null];
}


function roleChip(role) {
  return role ? h("span", { class: "role-chip", title: "Role" }, ROLE_LABEL[role] || role) : null;
}

function ordinal(n) {
  const tail = n % 100 > 10 && n % 100 < 14 ? "th" : ["th", "st", "nd", "rd"][n % 10] || "th";
  return `${n}${tail}`;
}

/** A task's stop gate in the live queue (T20), a running one first; hived sends them in that order. */
function gateOn(id) {
  return (S.state?.gates || []).find((g) => g.task === id);
}

function gateBadge(g) {
  if (g.state === "running") {
    return h("span", { class: "badge starting", title: "Running the project's checks" }, h("i", { class: "pulse" }), "gate running");
  }
  return h("span", { class: "badge warn", title: "Waiting for another gate's checks to finish" }, `gate queued, ${ordinal(g.position)} in line`);
}

/** "T1 (core/**); T2 (a.rs)": a task's overlaps with running tasks (only under overlap = "rebase"). */
function overlapLines(t) {
  return t.overlaps.map((o) => `${o.task} (${o.files.join(", ")})`).join("; ");
}

/** "a.rs, b.rs: the test lives there": the files a task asked for and got (widen_files). */
function widenedLines(t) {
  return t.widened.map((w) => `${w.files.join(", ")}: ${w.why}`).join("; ");
}

function widenedBadge(t) {
  const n = new Set(t.widened.flatMap((w) => w.files)).size;
  return h("span", { class: "badge", title: `Added while being built. ${widenedLines(t)}` }, `+${plural(n, "file")}`);
}

function cardMeta(t) {
  const bits = [];
  const ag = agentOn(t.id);
  if (t.role) bits.push(roleChip(t.role));
  const risk = riskBadge(t);
  if (risk) bits.push(risk);
  if (t.claim) {
    bits.push(h("span", { class: `level ${t.claim.level}` }, cap(t.claim.level)));
    bits.push(h("span", null, [t.claim.agent, ag?.model].filter(Boolean).join(" · ")));
  }
  const line2 = [];
  const branch = t.claim?.branch || t.owner;
  if (branch) line2.push(h("span", { class: "mono" }, branch));
  if (t.stage !== "done") line2.push(h("span", { title: `in ${t.stage} since ${t.stage_since}` }, ago(t.stage_since)));

  const extra = [];
  if (t.stage === "planned") {
    const st = startState(t);
    if (st) {
      const d = waitingFor(t.id).find((x) => x.kind === "start.requested");
      const late = startLate(t);
      extra.push(h("span", { class: "badge starting", title: "Asked the organiser to start it" }, h("i", { class: "pulse" }),
        late ? (d ? waitingLine(d) : "still waiting for the organiser session") : "starting…"));
    } else if (t.ready) extra.push(h("span", { class: "badge ok" }, "ready"));
    else {
      const byId = tasksById();
      const waiting = t.depends.filter((d) => byId.get(d)?.stage !== "done");
      if (waiting.length) extra.push(h("span", null, `waits on ${waiting.join(", ")}`));
    }
  }
  const gate = gateOn(t.id);
  if (gate) extra.push(gateBadge(gate));
  if (t.overlaps?.length) extra.push(h("span", { class: "badge", title: `Changes the same files as running tasks; rebased at merge. ${overlapLines(t)}` }, `overlaps ${t.overlaps.map((o) => o.task).join(", ")}`));
  if (t.widened?.length) extra.push(widenedBadge(t));
  if (t.stage === "verifying" || t.stage === "building") {
    const g = lastOf(t.id, "gate.run");
    if (g && g.data) {
      const d = g.data;
      if (t.stage === "verifying") extra.push(h("span", null, `gate ${d.attempt} of ${d.max}`));
      else if (d.result === "fail") extra.push(h("span", { class: "badge bad" }, `gate failed ${d.attempt}/${d.max}`));
    } else if (t.stage === "verifying" && !gate) extra.push(h("span", null, "gate running"));
  }
  if (t.stage === "review") {
    const n = findings(t.id).length;
    extra.push(h("span", null, n ? plural(n, "finding") : "no findings yet"));
  }
  if (t.stage === "blocked" && t.blocked_reason) extra.push(h("span", { class: "badge bad" }, t.blocked_reason));
  if (t.stage === "needs-you") {
    const n = needFor(t.id);
    if (n) extra.push(h("span", { class: "badge warn" }, REASON_LABEL[n.reason] || n.reason));
  }
  const checks = t.done_when || [];
  if (checks.length && t.stage !== "done" && t.stage !== "planned") {
    const done = checks.filter((c) => c.done).length;
    extra.push(h("span", { title: "done-when items ticked" }, `☑ ${done}/${checks.length}`));
  }
  const lines = [bits, line2, extra].filter((l) => l.length).map((l) => h("div", { class: "meta" }, l));
  if (t.stage === "planned" && t.ready && whyAsked(t)) {
    lines.push(h("div", { class: "meta why-asked", style: "white-space: normal" }, whyAsked(t)));
  }
  for (const d of waitingFor(t.id).filter((x) => x.kind !== "start.requested")) {
    lines.push(h("div", { class: "meta waiting", style: "color: var(--needs); white-space: normal" }, waitingLine(d)));
  }
  return lines;
}

/** A task's actions not yet taken by the session they're for (T17). */
function waitingFor(id) {
  return (S.deliveries || []).filter((d) => d.task === id);
}

/** One line for a card while its action waits (same words as the panel's deliver.ts). */
function waitingLine(d) {
  const whose = d.task ? `${d.task}'s session` : "the session that asked";
  if (d.gone) return `${whose} has ended: this waits until it's back`;
  if (!d.to || !d.to.session) return "waiting for the organiser session to pick this up";
  return `waiting for ${whose} to pick this up`;
}

/** The one thing worth doing from the board, if any: approve a merge or a plan, or release a claim. */
function cardActions(t) {
  const acts = [];
  if (t.stage === "needs-you" && (t.approved || needFor(t.id)?.reason === "merge")) acts.push(approveAction("card", t));
  acts.push(planAction("card", t));
  acts.push(releaseAction("card", t));
  const shown = acts.filter(Boolean);
  return shown.length ? h("div", { class: "card-actions" }, shown) : null;
}

function renderBoard() {
  const board = $("board");
  const tasks = S.state?.tasks || [];
  const by = Object.fromEntries(STAGES.map((s) => [s, []]));
  for (const t of tasks) (by[t.stage] || (by[t.stage] = [])).push(t);
  const cols = STAGES.filter((s) => ALWAYS.has(s) || by[s].length);
  // A question open on a card that moved meanwhile (another window) is closed, not sent (T13).
  if (S.dq) {
    const cur = tasksById().get(S.dq.id);
    if (!cur || cur.stage !== S.dq.from) {
      if (cur) S.ui.msg[`drag:${S.dq.id}`] = { ok: false, text: `${cur.id} moved to ${STAGE_LABEL[cur.stage] || cur.stage} while you were deciding; ask again.` };
      S.dq = null;
    }
  }
  board.replaceChildren(...cols.map((s) => {
    const strip = S.dq && S.dq.to === s ? dragQuestion(tasksById().get(S.dq.id), s) : null;
    return h("div", { class: `col${by[s].length || strip ? "" : " is-empty"}`, dataset: { stage: s } },
      h("div", { class: "col-head" }, h("span", { class: "dot" }), STAGE_LABEL[s], h("span", { class: "n" }, String(by[s].length))),
      by[s].length || strip
        ? h("div", { class: "cards" }, strip, by[s].map((t) =>
          h("div", { class: "card", dataset: { stage: t.stage }, ...dragAttrs(t) },
            grip(t),
            h("button", { class: "card-main", type: "button", onclick: () => openTask(t.id) },
              h("div", { class: "title" }, h("span", { class: "id" }, t.id), t.title),
              cardMeta(t)),
            cardActions(t),
            S.dq?.id === t.id ? null : actMsg(`drag:${t.id}`))))
        : h("div", { class: "col-empty" }, "—"));
  }));
  if (S.drag) applyDragClasses();
}

// ---------- drag between columns (T13, docs/components/dashboard.md#drag-between-columns-t13) ----------
// A faster way to the actions that already exist: a drop asks one short question, then posts the
// move route (hived says what's allowed). Planned -> building asks the organiser to start the task.

/** hived's open start request for a planned task: `{ts}`, or null (see TaskView.start_requested). */
function startState(t) {
  return t.stage === "planned" && t.start_requested ? { ts: t.start_requested } : null;
}
/** Waiting past the 2-minute mark: the person may ask again. */
function startLate(t) {
  const st = startState(t);
  return !!st && Date.now() - Date.parse(st.ts) > START_WAIT_MS;
}

const HINT_ID = "drag-hint";
function dragAttrs(t) {
  if (t.stage === "done" || t.stage === "blocked" || (startState(t) && !startLate(t))) return {};
  return {
    tabindex: "0", role: "button", "aria-roledescription": "draggable card", "aria-describedby": HINT_ID,
    "aria-label": `${t.id} ${t.title}`, "data-drag": t.id,
  };
}

/** A small handle for fingers: touch-action is off here only, so the rest of a card still scrolls the page. */
function grip(t) {
  return dragAttrs(t)["data-drag"] ? h("span", { class: "drag-grip", "aria-hidden": "true", title: "Drag" }, "⠿") : null;
}

function pausedText() {
  const p = S.state?.paused;
  if (!p) return "";
  const since = p.since ? ` since ${p.since.replace("T", " ").replace(/:\d\dZ$/, "")}` : "";
  return `Paused by ${p.by}${since}: nothing starts until it's resumed.`;
}

/** How column `col` treats the held card: lit, refuse (with its text) or dim. */
function dropState(t, col) {
  if (col === t.stage) return { kind: "dim", own: true };
  const gap = `${t.id} can't go from ${t.stage} to ${col}`;
  if (t.stage === "done" || t.stage === "blocked") return { kind: "dim", text: gap };
  if (col === "blocked") return { kind: "lit" };
  const ok = (CAN_MOVE[t.stage] || []).includes(col);
  if (!ok) return { kind: "dim", text: gap };
  if (col === "done") {
    const approve = t.stage === "needs-you" && !t.approved && needFor(t.id)?.reason === "merge";
    return { kind: "refuse", text: approve ? `${MERGE_TEXT} Approve the merge on the card.` : MERGE_TEXT, lock: "Merges go through the organiser" };
  }
  if (col === "building" && t.stage === "planned" && S.state?.paused) {
    const text = pausedText();
    return { kind: "refuse", text, lock: text };
  }
  return { kind: "lit" };
}

function announce(text) {
  let el = $("drag-live");
  if (!el) {
    el = h("div", { id: "drag-live", class: "sr-only", "aria-live": "polite" });
    document.body.append(el, h("div", { id: HINT_ID, class: "sr-only" }, "Press Space to pick up"));
  }
  el.textContent = text;
}

function applyDragClasses() {
  const d = S.drag;
  const t = d && tasksById().get(d.id);
  if (!t) return;
  for (const col of document.querySelectorAll("#board .col")) {
    const st = dropState(t, col.dataset.stage);
    col.classList.remove("drag-lit", "drag-refuse", "drag-dim", "drag-target", "drag-own");
    col.classList.add(`drag-${st.kind}`);
    if (d.target === col.dataset.stage && (d.mode === "key" || (!st.own && st.kind !== "dim"))) col.classList.add("drag-target");
    col.classList.toggle("drag-own", st.own === true);
    col.querySelector(":scope > .drop-hint")?.remove();
    const empty = !col.querySelector(".card");
    const label = st.kind === "lit" ? (empty ? "Drop here" : "Drop to move") : st.kind === "refuse" ? st.lock : (empty ? "Drop here" : "");
    if (label && st.kind !== "dim") col.querySelector(".col-head").after(h("div", { class: "drop-hint" }, label));
    col.setAttribute("aria-description", st.kind === "lit" ? "Allowed" : st.kind === "refuse" ? `Not allowed: ${st.lock}` : "Not allowed");
  }
  for (const el of document.querySelectorAll(`[data-drag="${CSS.escape(d.id)}"]`)) el.classList.add("drag-held");
}

function clearDragMarks() {
  for (const el of document.querySelectorAll(".drag-held")) el.classList.remove("drag-held");
  for (const col of document.querySelectorAll("#board .col")) {
    col.classList.remove("drag-lit", "drag-refuse", "drag-dim", "drag-target", "drag-own");
    col.removeAttribute("aria-description");
    col.querySelector(":scope > .drop-hint")?.remove();
  }
  document.querySelector(".drag-ghost")?.remove();
}

function beginDrag(id, mode, at, where) {
  const t = tasksById().get(id);
  if (!t || S.drag || !dragAttrs(t)["data-drag"]) return false;
  S.drag = { id, from: t.stage, mode, target: t.stage, where: where || "board" };
  S.ui.busy.drag = true;
  if (mode === "pointer") {
    const title = t.title.length > 28 ? `${t.title.slice(0, 27)}…` : t.title;
    const g = h("div", { class: "drag-ghost", title: t.title }, h("span", { class: "id" }, t.id), title);
    document.body.append(g);
    moveGhost(at);
  }
  applyDragClasses();
  const ok = Object.entries(CAN_MOVE).find(([k]) => k === t.stage)?.[1] || [];
  announce(`Picked up ${t.id}. Columns you can drop it on: ${ok.filter((c) => c !== "done").map((c) => STAGE_LABEL[c]).join(", ") || "none"}.`);
  return true;
}

function moveGhost(at) {
  const g = document.querySelector(".drag-ghost");
  if (g && at) { g.style.left = `${at.x + 12}px`; g.style.top = `${at.y + 12}px`; }
}

function finishDrag() {
  const d = S.drag;
  S.drag = null;
  delete S.ui.busy.drag;
  clearDragMarks();
  return d;
}

function cancelDrag(why) {
  const d = finishDrag();
  if (!d) return;
  if (why) banner(why);
  const t = tasksById().get(d.id);
  announce(`Cancelled. ${d.id} stays in ${STAGE_LABEL[t?.stage] || d.from}.`);
  focusCard(d.id, d.where);
}

/** Puts focus back on the card that was picked up (the lane's copy or the board's). */
function focusCard(id, where) {
  setTimeout(() => {
    const root = where === "need" ? $("needs") : $("board");
    (root?.querySelector(`[data-drag="${CSS.escape(id)}"]`) || document.querySelector(`[data-drag="${CSS.escape(id)}"]`))?.focus({ preventScroll: true });
  }, 0);
}

/** Drops whatever drag or question is open, with nothing sent (leaving the project, say). */
function clearDrag() {
  if (S.drag) finishDrag();
  S.dq = null;
}

/** Puts the held card down on column `col`: a question for a lit column, a message otherwise. */
function dropOn(d, col) {
  const t = tasksById().get(d.id);
  if (!t || !col) return;
  const st = dropState(t, col);
  const key = `drag:${t.id}`;
  if (st.own) { announce(`Cancelled. ${t.id} stays in ${STAGE_LABEL[t.stage]}.`); return; }
  if (st.kind !== "lit") {
    S.ui.msg[key] = { ok: false, text: st.text };
    announce(`${STAGE_LABEL[col]}. Not allowed: ${st.lock || st.text}`);
    clearTimeout(S.dragMsgTimer);
    S.dragMsgTimer = setTimeout(() => { if (S.ui.msg[key]?.text === st.text) { delete S.ui.msg[key]; whenIdle(redraw); } }, 12000);
    redraw();
    return;
  }
  delete S.ui.msg[key];
  S.dq = { id: t.id, from: t.stage, to: col, where: d.where, at: Date.now() };
  announce(`Dropped ${t.id} on ${STAGE_LABEL[col]}. Question: ${dragSpec(t, col).prompt}`);
  redraw();
  focusField(key);
}

/** The question, its fields and what it sends, for moving `t` to `to`. */
function dragSpec(t, to) {
  const id = t.id;
  const key = `drag:${id}`;
  const label = STAGE_LABEL[to] || to;
  const move = (reason) => act(key, `${id} moved to ${label}`, "POST", taskPath(id, "move"), reason ? { to, reason } : { to });
  const text = { field: "input", placeholder: "why?" };
  if (to === "blocked") {
    return { prompt: `Block ${id}? What is it waiting on?`, confirm: "Block", field: "input", placeholder: "waiting on…", required: "Say what it is waiting on.", run: move };
  }
  if (t.stage === "planned" && to === "building") {
    const waiting = t.depends.filter((x) => tasksById().get(x)?.stage !== "done");
    if (!t.ready && waiting.length) return { prompt: `Start ${id}? It isn't ready yet: waiting for ${waiting.join(", ")}`, confirm: "Start", disabled: true, run: () => {} };
    return { prompt: `Start ${id} now?`, confirm: "Start", run: () => act(key, `Asked the organiser to start ${id}`, "POST", taskPath(id, "move"), { to: "building" }) };
  }
  if (to === "building") {
    return { prompt: `Send ${id} back to building? What needs fixing?`, confirm: "Send back", field: "input", placeholder: "what needs fixing?", required: "Say what needs fixing.", run: move };
  }
  if (t.stage === "building" && to === "planned") {
    if (!t.claim) return { prompt: `Move ${id} to Planned?`, confirm: "Move", run: () => move() };
    return { prompt: `Release ${id}? Its session is told to stop; the work stays on its branch.`, confirm: "Release", cls: "warn",
      run: () => act(key, `${id} released`, "POST", taskPath(id, "release")) };
  }
  if (to === "needs-you") return { prompt: `Move ${id} to Needs you? Why does it need a person?`, confirm: "Move", ...text, required: "Say why it needs a person.", run: move };
  if (t.stage === "building" && to === "verifying") return { prompt: `Move ${id} to verifying? The gate normally does this.`, confirm: "Move", ...text, run: move };
  return { prompt: `Move ${id} to ${label}?`, confirm: "Move", run: () => move() };
}

/** Closes the open question without sending, and puts focus back on the card. */
function cancelQuestion() {
  const q = S.dq;
  if (!q) return;
  S.dq = null;
  delete S.ui.text[`drag:${q.id}`];
  delete S.ui.msg[`drag:${q.id}`];
  announce(`Cancelled. ${q.id} stays in ${STAGE_LABEL[q.from]}.`);
  redraw();
  focusCard(q.id, q.where);
}

/** The question strip in the target column. */
function dragQuestion(t, to) {
  if (!t) return null;
  const key = `drag:${t.id}`;
  const sp = dragSpec(t, to);
  const stale = isStale();
  return h("div", {
    class: "drag-q", dataset: { task: t.id },
    onkeydown: (ev) => { if (ev.key === "Escape" && !S.ui.busy[key]) { ev.stopPropagation(); cancelQuestion(); } },
  }, formAction(key, {
    always: true, cancelable: true, onCancel: () => { const w = S.dq?.where; S.dq = null; announce(`Cancelled. ${t.id} stays in ${STAGE_LABEL[t.stage]}.`); focusCard(t.id, w); },
    prompt: stale ? `${sp.prompt} (reconnecting…)` : sp.prompt, confirm: sp.confirm, cls: sp.cls, field: sp.field,
    placeholder: sp.placeholder, required: sp.required, disabled: sp.disabled || stale,
    run: async (v) => {
      await sp.run(v);
      if (S.ui.msg[key]?.ok) { S.dq = null; redraw(); }
    },
  }));
}

// Pointer drags: press on a card, move 5 px (touch: hold 300 ms first), drop on a column.
const dragPress = { id: null, x: 0, y: 0, touch: false, timer: null };
function clearPress() { clearTimeout(dragPress.timer); dragPress.id = null; }
const NO_DRAG = "input, textarea, select, a, .act-form, .card-actions, .acts, .act, .checks, .act-msg, .drag-q";

document.addEventListener("pointerdown", (e) => {
  if (e.button !== 0 || e.ctrlKey || S.drag || S.mode !== "project") return;
  const src = e.target.closest?.("[data-drag]");
  if (!src || e.target.closest(NO_DRAG)) return;
  // A finger drags by the grip at once; elsewhere on a card it takes a 300 ms hold (a swipe there scrolls).
  Object.assign(dragPress, { id: src.dataset.drag, x: e.clientX, y: e.clientY, touch: e.pointerType === "touch" && !e.target.closest(".drag-grip"), where: src.closest("#needs") ? "need" : "board" });
  clearTimeout(dragPress.timer);
  if (dragPress.touch) dragPress.timer = setTimeout(() => { if (dragPress.id && beginDrag(dragPress.id, "pointer", dragPress, dragPress.where)) dragPress.started = true; }, 300);
}, true);

document.addEventListener("pointermove", (e) => {
  if (!S.drag && dragPress.id) {
    const far = Math.hypot(e.clientX - dragPress.x, e.clientY - dragPress.y) > 5;
    if (dragPress.touch) { if (far) clearPress(); return; }
    if (far && beginDrag(dragPress.id, "pointer", { x: e.clientX, y: e.clientY }, dragPress.where)) dragPress.started = true;
    else if (far) clearPress();
  }
  if (S.drag?.mode !== "pointer") return;
  moveGhost({ x: e.clientX, y: e.clientY });
  const col = document.elementFromPoint(e.clientX, e.clientY)?.closest?.("#board .col");
  const target = col ? col.dataset.stage : null;
  if (target !== S.drag.target) { S.drag.target = target; applyDragClasses(); }
  if (e.pointerType === "touch") e.preventDefault();
}, { capture: true, passive: false });

for (const k of ["pointerup", "pointercancel"]) {
  document.addEventListener(k, (e) => {
    const started = dragPress.started;
    clearPress();
    dragPress.started = false;
    if (!S.drag || S.drag.mode !== "pointer") return;
    if (started) {
      // The press that ended the drag must not also open the card.
      const stop = (ev) => { ev.stopPropagation(); ev.preventDefault(); };
      document.addEventListener("click", stop, { capture: true, once: true });
      setTimeout(() => document.removeEventListener("click", stop, true), 0);
    }
    const target = e.type === "pointerup" ? S.drag.target : null;
    const d = finishDrag();
    if (target) dropOn(d, target); else if (d) announce(`Cancelled. ${d.id} stays where it was.`);
  }, true);
}

// Keyboard: Space or Enter on a card picks it up; arrows choose a column; Enter drops; Escape puts it down.
document.addEventListener("keydown", (e) => {
  const d = S.drag;
  if (d?.mode === "key") {
    const cols = [...document.querySelectorAll("#board .col")];
    let i = Math.max(0, cols.findIndex((c) => c.dataset.stage === d.target));
    if (e.key === "ArrowRight" || e.key === "ArrowLeft") {
      e.preventDefault();
      i = Math.min(cols.length - 1, Math.max(0, i + (e.key === "ArrowRight" ? 1 : -1)));
      d.target = cols[i].dataset.stage;
      applyDragClasses();
      const t = tasksById().get(d.id);
      const st = dropState(t, d.target);
      announce(st.own ? `${STAGE_LABEL[d.target]}. This is where ${d.id} is.` : st.kind === "lit" ? `${STAGE_LABEL[d.target]}. Allowed.` : st.kind === "refuse" ? `${STAGE_LABEL[d.target]}. Not allowed: ${st.lock.toLowerCase()}` : `${STAGE_LABEL[d.target]}. Not allowed.`);
    } else if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      const target = d.target;
      finishDrag();
      dropOn(d, target);
    } else if (e.key === "Escape" || e.key === "Tab") {
      if (e.key === "Escape") e.preventDefault();
      cancelDrag();
    }
    return;
  }
  if ((e.key === " " || e.key === "Enter") && e.target?.dataset?.drag && !S.dq) {
    e.preventDefault();
    beginDrag(e.target.dataset.drag, "key", null, e.target.closest("#needs") ? "need" : "board");
  }
}, true);

function renderAgents() {
  const el = $("agents");
  const agents = [...(S.state?.agents || [])].sort((a, b) => LEVELS.indexOf(a.level) - LEVELS.indexOf(b.level));
  const count = (l) => agents.filter((a) => a.level === l).length;
  el.replaceChildren(
    h("div", { class: "levels" }, LEVELS.map((l) => {
      const n = count(l);
      return h("span", { style: `color:var(--${l})`, title: `${plural(n, cap(l) + " agent")}` },
        h("span", { style: "color:var(--muted)" }, cap(l)),
        n ? Array.from({ length: Math.min(n, 6) }, () => h("i", { class: "pip on" })) : h("i", { class: "pip" }));
    })),
    agents.length
      ? h("div", { class: "agents" }, agents.map((a) =>
        h("div", { class: "agent" },
          h("span", { class: `level ${a.level}` }, cap(a.level)),
          h("span", { class: "role" }, a.role),
          h("span", { class: "since", title: `since ${a.since}` }, ago(a.since)),
          h("div", { class: "sub" },
            [a.model, a.task ? h("button", { class: "tasklink", type: "button", onclick: () => openTask(a.task) }, a.task) : "no task", a.branch ? h("span", { class: "mono" }, a.branch) : null]
              .filter(Boolean).flatMap((x, i) => (i ? [" · ", x] : [x]))))))
      : h("p", { class: "muted" }, "No agents running."),
  );
}

function fillSelect(sel, label, values, current) {
  const want = ["", ...values];
  const have = [...sel.options].map((o) => o.value);
  if (want.join("\u0000") !== have.join("\u0000")) {
    sel.replaceChildren(...want.map((v) => h("option", { value: v }, v || label)));
  }
  sel.value = want.includes(current) ? current : "";
}

function renderLog() {
  const list = $("log");
  if (!list) return;
  const uniq = (f) => [...new Set(S.events.map(f).filter(Boolean))].sort();
  fillSelect($("f-task"), "All tasks", uniq((e) => e.task), S.filter.task);
  fillSelect($("f-agent"), "All agents", uniq((e) => e.agent), S.filter.agent);
  fillSelect($("f-kind"), "All kinds", uniq((e) => e.kind), S.filter.kind);
  const f = S.filter;
  const shown = S.events.filter((e) =>
    (!f.task || e.task === f.task) && (!f.agent || e.agent === f.agent) && (!f.kind || e.kind === f.kind));
  const rows = shown.slice(-300).reverse().map((e) => {
    const li = h("li", { class: `ev ${kindClass(e)}${e._fresh ? " fresh" : ""}` },
      h("time", { datetime: e.ts, title: e.ts }, clock(e.ts)),
      h("span", { class: "kind" }, e.kind),
      h("span", { class: "what" },
        e.task ? [h("button", { class: "tasklink", type: "button", onclick: () => openTask(e.task) }, e.task), " "] : null,
        summary(e),
        e.agent ? h("span", { class: "who" }, ` — ${e.agent}${e.level ? ` (${e.level})` : ""}`) : null));
    e._fresh = false;
    return li;
  });
  list.replaceChildren(...(rows.length ? rows : [h("li", { class: "muted pad" }, S.events.length ? "No events match." : "No events yet.")]));
}

// ---------- task detail ----------

function closeDrawer() { location.hash = viewHref(S.name); }

function renderDrawer() {
  const drawer = $("drawer");
  const scrim = $("scrim");
  const id = S.route.view === "project" ? S.route.task : null;
  const t = id && S.state ? tasksById().get(id) : null;
  drawer.hidden = scrim.hidden = !id || isStale();
  if (!id) { if (typeof recordsClosed === "function") recordsClosed(); return; }
  if (!t) {
    drawer.replaceChildren(h("button", { class: "close", type: "button", onclick: closeDrawer }, "Close"),
      h("h1", null, id), h("p", { class: "muted" }, S.state ? "No such task in this project." : "Loading…"));
    // A removed task keeps its records: they can still be read and deleted here.
    if (S.state && typeof recordsSection === "function") drawer.append(recordsSection(S.name, id, "gone"));
    return;
  }
  const ag = agentOn(t.id);
  const evs = timelineFor(t.id);
  const gates = evs.filter((e) => e.kind === "gate.run");
  const fs = evs.filter((e) => e.kind === "review.finding");
  const need = needFor(t.id);
  const facts = [
    ["Stage", h("span", { class: "stage-pill", dataset: { stage: t.stage } }, STAGE_LABEL[t.stage]), ` · ${since(t.stage_since)}`],
    need && [needsSplit().organiser.includes(need) ? "With organiser" : "Needs you", h("span", { class: "reason" }, REASON_LABEL[need.reason] || need.reason), needDetail(need, t) ? ` ${needDetail(need, t)}` : ""],
    t.approved && ["Merge", h("span", { style: "color: var(--ok); white-space: normal" }, approvedLine(t))],
    t.blocked_reason && ["Blocked", t.blocked_reason],
    t.role && ["Role", roleChip(t.role)],
    riskFacts(t),
    t.claim && ["Agent", h("span", { class: `level ${t.claim.level}` }, cap(t.claim.level)), ` ${t.claim.agent}${ag?.model ? ` · ${ag.model}` : ""} · claimed ${since(t.claim.since)}`],
    (t.claim?.branch || t.owner) && ["Branch", h("span", { class: "mono" }, t.claim?.branch || t.owner)],
    ["Spec", /^https?:\/\//.test(t.spec) ? h("a", { href: t.spec, target: "_blank", rel: "noopener" }, t.spec) : h("span", { class: "mono" }, t.spec || "—")],
    ["Depends", t.depends.length ? t.depends.map((d, i) => [i ? ", " : "", h("button", { class: "tasklink", type: "button", onclick: () => openTask(d) }, d)]) : "none"],
    ["Files", t.files.length ? h("span", { class: "mono" }, t.files.join(", ")) : "none",
      t.widened?.length && h("div", null, `Added while being built: ${widenedLines(t)}`)],
    t.overlaps?.length && ["Overlaps", h("span", { class: "mono" }, overlapLines(t))],
    t.stage === "planned" && ["Ready", t.ready ? h("span", { class: "badge ok" }, "ready") : "not yet"],
  ].filter(Boolean);

  const qs = questionsFor(t.id);
  const acts = [
    t.stage === "needs-you" && !t.approved ? approveAction("drawer", t) : null,
    planAction("drawer", t),
    sendBackAction("drawer", t),
    releaseAction("drawer", t),
    h("div", { class: "act" }, h("button", { class: "btn", type: "button", "data-fk": `drawer:${t.id}:edit`, onclick: () => openTaskForm(t) }, "Edit task")),
  ].filter(Boolean);

  const tl = S.timeline && S.timeline.task === t.id ? S.timeline : null;
  const decided = (S.state.conveyor?.decisions || []).filter((d) => d.task === t.id);
  put(drawer,
    h("button", { class: "close", type: "button", onclick: closeDrawer }, "Close"),
    h("div", { class: "mono muted" }, t.id),
    h("h1", null, t.title),
    h("dl", { class: "facts" }, facts.map(([k, ...v]) => [h("dt", null, k), h("dd", null, v)])),
    qs.length ? h("section", null, h("h2", null, qs.length === 1 ? "Question" : `Questions · ${qs.length}`),
      qs.map((q) => h("div", { class: "qa" },
        h("div", { class: "question" }, h("span", { class: "mono muted" }, q.id), " ", q.text),
        parseContext(q.context).rest ? h("div", { class: "faint small" }, "More: ", h("span", { class: "mono", style: "white-space: pre-wrap" }, parseContext(q.context).rest)) : null,
        optionButtons("drawer", q),
        answerAction("drawer", q)))) : null,
    acts.length ? h("section", null, h("h2", null, "Actions"), h("div", { class: "acts" }, acts)) : null,
    decided.length ? h("section", null, h("h2", null, "Decided by organiser"),
      h("ul", { class: "decisions" }, decided.map((d) => decisionLine("drawer", d)))) : null,
    t.done_when.length ? h("section", null, h("h2", null, `Done when · ${t.done_when.filter((c) => c.done).length}/${t.done_when.length}`),
      h("ul", { class: "checks" }, t.done_when.map((c, i) => c.manual
        ? tickBox("drawer", t, c, i)
        : h("li", { class: c.done ? "done" : "" },
          h("span", { class: "box" }, c.done ? "[x]" : "[ ]"),
          h("span", { class: "text" }, c.text)))),
      t.done_when.some((c) => c.manual) ? h("p", { class: "faint small" }, "Manual checks are yours: try it, then tick it.") : null) : null,
    gates.length ? h("section", null, h("h2", null, "Gate runs"),
      h("ul", { class: "findings" }, gates.map((g) => h("li", { class: kindClass(g) },
        h("span", { class: `badge ${g.data.result === "pass" ? "ok" : "bad"}` }, g.data.result),
        ` attempt ${g.data.attempt} of ${g.data.max} · ${Math.round(g.data.seconds)}s · `,
        h("span", { class: "faint" }, since(g.ts)))))) : null,
    fs.length ? h("section", null, h("h2", null, `Review findings · ${fs.length}`),
      h("ul", { class: "findings" }, fs.map((f) => h("li", null,
        h("span", { class: `badge ${/block|high|crit/i.test(f.data.severity) ? "bad" : "plain"}` }, f.data.severity), " ",
        h("span", { class: "mono" }, f.data.file), ": ", f.data.summary)))) : null,
    h("section", null, h("h2", null, `Timeline${evs.length ? ` · ${evs.length}` : ""}`),
      tl && tl.loading && !evs.length ? h("p", { class: "muted" }, "Loading…") : null,
      tl && tl.error ? h("p", { class: "faint small" }, `Showing recent events only (${tl.error}).`) : null,
      evs.length
        ? h("ol", { class: "timeline" }, evs.map((e) => h("li", { class: kindClass(e) },
          h("time", { datetime: e.ts, title: e.ts }, ago(e.ts) === "now" || Date.now() - Date.parse(e.ts) < 864e5 ? clock(e.ts) : new Date(e.ts).toLocaleDateString([], { month: "short", day: "numeric" })),
          summary(e) || e.kind,
          e.agent ? h("span", { class: "faint" }, ` — ${e.agent}`) : null)))
        : tl && tl.loading ? null : h("p", { class: "muted" }, "No events for this task yet.")),
    typeof recordsSection === "function" ? recordsSection(S.name, t.id, `${t.stage} ${gates.length} ${fs.length}`) : null,
  );
}

// ---------- editing the board (T24) ----------
// The board lives only in hived: these forms use POST /api/projects/{p}/tasks,
// PATCH and DELETE /api/projects/{p}/tasks/{id}, and GET/PUT /api/projects/{p}/rules
// (docs/hived-contract.md#http). They sit in a <dialog>, outside the board and drawer, so
// the live redraws never touch what the person is typing.

const STARTING = ["planned", "backlog", "spec"];
const REMOVABLE = new Set(["backlog", "spec", "planned", "blocked", "done"]);
const linesOf = (text) => String(text || "").split("\n").map((x) => x.trim()).filter(Boolean);
/** A comma list; commas inside {…} belong to a glob (`src/{a,b}.rs`), as hived reads it. */
const listOf = (text) => {
  const out = [];
  let depth = 0, cur = "";
  for (const c of String(text || "")) {
    if (c === "{") depth++;
    else if (c === "}") depth = Math.max(0, depth - 1);
    else if (c === "," && depth === 0) { out.push(cur); cur = ""; continue; }
    cur += c;
  }
  out.push(cur);
  return out.map((x) => x.trim()).filter(Boolean);
};
const sameList = (a, b) => a.length === b.length && a.every((x, i) => x === b[i]);

function boardDialog() {
  let d = $("board-dialog");
  if (!d) {
    d = h("dialog", { id: "board-dialog", class: "board-dialog", "aria-labelledby": "board-dialog-title" });
    document.body.append(d);
  }
  return d;
}

function closeBoardDialog() {
  const d = $("board-dialog");
  if (d && d.open) d.close();
}

/** A labelled field; `hint` under it. */
function bdField(label, el, hint) {
  return h("label", { class: "bd-field" }, h("span", { class: "bd-label" }, label), el, hint ? h("span", { class: "hint" }, hint) : null);
}

/** Runs one write from a dialog: disables its buttons, shows hived's error in `msg`. */
async function dialogSend(d, msg, method, url, body, done) {
  const buttons = [...d.querySelectorAll("button")];
  buttons.forEach((b) => { b.disabled = true; });
  msg.hidden = true;
  try {
    const v = await send(method, url, body);
    closeBoardDialog();
    toast(done(v));
    scheduleRefresh();
    return v;
  } catch (e) {
    msg.textContent = errText(e);
    msg.hidden = false;
    return null;
  } finally {
    buttons.forEach((b) => { b.disabled = false; });
  }
}

/** New task (`t` null) or Edit task. */
function openTaskForm(t) {
  if (!S.name) return;
  const d = boardDialog();
  const edit = !!t;
  const input = (name, value, attrs) => h("input", { type: "text", name, value: value || "", autocomplete: "off", ...attrs });
  const title = input("title", t?.title, { required: true, placeholder: "Short imperative title" });
  const spec = input("spec", t?.spec, { placeholder: "docs/spec.md#part" });
  const files = input("files", (t?.files || []).join(", "), { placeholder: "src/thing/**, docs/thing.md" });
  const depends = input("depends", (t?.depends || []).join(", "), { placeholder: "T1, T2" });
  const role = h("select", { name: "role" },
    h("option", { value: "" }, "Developer (default)"),
    ROLES.filter(([k]) => k !== "developer").map(([k, label]) => h("option", { value: k, selected: t?.role === k }, label)),
    h("option", { value: "developer", selected: t?.role === "developer" }, "Developer"));
  const stage = edit ? null : h("select", { name: "stage" }, STARTING.map((x) => h("option", { value: x }, STAGE_LABEL[x] || x)));
  // Under conveyor only the person's own level shows as picked; a level hive gave is "Hive
  // decides". Without it nothing rates tasks, so whatever level there is shows.
  const rates = !!S.state?.conveyor?.on;
  const theirs = (!rates || t?.risk_by === "you") && t?.risk || "";
  const hives = !rates ? "Not set (counts as high)" : t?.risk && !theirs ? `Hive decides (${t.risk} now)` : "Hive decides";
  const risk = h("select", { name: "risk" },
    [["", hives], ["low", "Low"], ["medium", "Medium"], ["high", "High"]].map(([v, label]) =>
      h("option", { value: v, selected: theirs === v }, label)));
  // Under conveyor a bare title is an idea hive works out, so it starts in backlog.
  const belt = !edit && !!S.state?.conveyor?.on;
  let stagePicked = false;
  if (belt) stage.addEventListener("change", () => { stagePicked = true; });
  const doneWhen = h("textarea", { name: "done_when", rows: 5, placeholder: "One item per line. Start one with “Manual check:” when a person must check it." });
  doneWhen.value = (t?.done_when || []).map((c) => c.text).join("\n");
  const msg = h("div", { class: "act-msg bad", role: "alert", hidden: true });
  const path = `/api/projects/${enc(S.name)}/tasks`;

  const save = (ev) => {
    ev.preventDefault();
    const body = {
      title: title.value.trim(),
      spec: spec.value.trim(),
      files: listOf(files.value),
      depends: listOf(depends.value),
      done_when: linesOf(doneWhen.value),
    };
    if (!body.title) { msg.textContent = "A task needs a title."; msg.hidden = false; title.focus(); return; }
    if (role.value) body.role = role.value;
    if (!edit) {
      if (risk.value) body.risk = risk.value;
      body.stage = belt && !stagePicked && !body.done_when.length ? "backlog" : stage.value;
      dialogSend(d, msg, "POST", path, body, (v) => `Added ${v.id}`).then((v) => { if (v) openTask(v.id); });
      return;
    }
    // Only what changed: an unchanged field never overwrites a change made meanwhile.
    const changed = {};
    if (body.title !== t.title) changed.title = body.title;
    if (body.spec !== t.spec) changed.spec = body.spec;
    if (!sameList(body.files, t.files)) changed.files = body.files;
    if (!sameList(body.depends, t.depends)) changed.depends = body.depends;
    if (!sameList(body.done_when, t.done_when.map((c) => c.text))) changed.done_when = body.done_when;
    // Back to "Developer (default)" sends null, which clears the role.
    if (role.value !== (t.role || "")) changed.role = role.value || null;
    if (risk.value !== theirs) changed.risk = risk.value || null;
    if (!Object.keys(changed).length) { closeBoardDialog(); return; }
    dialogSend(d, msg, "PATCH", `${path}/${enc(t.id)}`, changed, () => `Saved ${t.id}`);
  };

  let confirming = false;
  const removable = edit && REMOVABLE.has(t.stage) && !t.claim;
  const remove = edit ? h("button", {
    class: "btn quiet danger", type: "button",
    title: removable ? "Remove this task from the board" : "Only an unclaimed task in backlog, spec, planned, blocked or done can be removed",
    disabled: !removable,
    onclick: (ev) => {
      if (!confirming) {
        confirming = true;
        ev.target.textContent = `Remove ${t.id}? Click again`;
        return;
      }
      dialogSend(d, msg, "DELETE", `${path}/${enc(t.id)}`, null, () => `Removed ${t.id}`).then((v) => { if (v) closeDrawer(); });
    },
  }, "Remove task") : null;

  put(d, h("form", { method: "dialog", class: "bd-form", onsubmit: save },
    h("h2", { id: "board-dialog-title" }, edit ? `Edit ${t.id}` : "New task"),
    bdField("Title", title, belt ? "A title is enough: hive works out the rest and starts it in Backlog." : null),
    bdField("Done when", doneWhen, edit ? "Ticks stay on items whose text you don't change." : null),
    h("div", { class: "bd-row" },
      bdField("Role", role),
      bdField("Risk", risk),
      stage ? bdField("Starts in", stage) : null),
    bdField("Files", files, "Glob patterns, separated by commas."),
    bdField("Depends on", depends, "Task ids, separated by commas."),
    bdField("Spec", spec),
    edit ? h("p", { class: "faint small" }, "Stage, claim and ticks don't change here: they move with the work.") : null,
    msg,
    h("div", { class: "act-row" },
      h("button", { class: "btn primary", type: "submit" }, edit ? "Save" : "Add task"),
      h("button", { class: "btn quiet", type: "button", onclick: closeBoardDialog }, "Cancel"),
      h("span", { class: "spacer" }),
      remove)));
  d.showModal();
  title.focus();
}

/** The board's intro and rules. */
async function openRulesForm() {
  if (!S.name) return;
  const d = boardDialog();
  let r = S.state?.rules;
  try { r = await getJSON(`/api/projects/${enc(S.name)}/rules`); } catch (_) { /* use the snapshot */ }
  r = r || { intro: "", rules: [] };
  const intro = h("textarea", { name: "intro", rows: 3, placeholder: "What this project is, for anyone reading the board." });
  intro.value = r.intro || "";
  const rules = h("textarea", { name: "rules", rows: 8, placeholder: "One rule per line. Every task follows them." });
  rules.value = (r.rules || []).join("\n");
  const msg = h("div", { class: "act-msg bad", role: "alert", hidden: true });
  const save = (ev) => {
    ev.preventDefault();
    dialogSend(d, msg, "PUT", `/api/projects/${enc(S.name)}/rules`,
      { rules: linesOf(rules.value), intro: intro.value.trim() },
      (v) => `Saved ${plural(v.rules.length, "rule")}`);
  };
  put(d, h("form", { method: "dialog", class: "bd-form", onsubmit: save },
    h("h2", { id: "board-dialog-title" }, "Board rules"),
    bdField("Rules", rules, "Each line is one rule. Agents get them with every task."),
    bdField("Intro", intro),
    msg,
    h("div", { class: "act-row" },
      h("button", { class: "btn primary", type: "submit" }, "Save rules"),
      h("button", { class: "btn quiet", type: "button", onclick: closeBoardDialog }, "Cancel"))));
  d.showModal();
  rules.focus();
}

// ---------- settings ----------

// Every key the form edits, with the value assumed when hive.toml leaves it out.
const SETTING_DEFAULTS = {
  "project.serial_files": "",
  "checks.on_edit": "",
  "checks.on_stop": "",
  "checks.max_stop_retries": "3",
  "roles.enabled": ROLES.map(([k]) => k).join(", "),
  ...Object.fromEntries(ROLES.map(([k, , , lvl]) => [`roles.${k}`, lvl])),
  "workflow.needs_you": "every-merge",
  "workflow.approve_plans": "no",
  "workflow.design_review": "no",
  "organiser.max_children": "3",
  "organiser.archive_after_merge": "no",
  "organiser.overlap": "refuse",
  "organiser.conveyor": "off",
  "organiser.autonomy": "careful",
  "organiser.push_after_merge": "no",
};
const NUMBER_KEYS = { "checks.max_stop_retries": [0, 20], "organiser.max_children": [1, 32] };
// Sections a preset sets; checks, files and the project's name stay yours.
const PRESET_SECTIONS = ["roles", "workflow", "organiser"];
// That includes conveyor, autonomy and push. Presets used to leave those alone so that none could turn
// conveyor on; Autonomous does turn it on, because the person picks it and presses Save (filling the
// form writes nothing), and so the others have to turn it off again.
const ALWAYS_ASKS = "possible data loss, money, publishing, security and its own rules, checks it can't fix and unclear specs";
const AUTONOMY = [
  ["careful", "Careful", "Only low-risk tasks"],
  ["balanced", "Balanced", "Low and medium risk"],
  ["hands-off", "Hands-off", "Every risk level"],
];
const NEEDS_YOU = [
  ["every-merge", "Every merge", "You approve each reviewed task before it's merged."],
  ["failures", "Only failures", "Clean reviews merge on their own; you hear about gates that give up and decisions."],
  ["manual-checks", "Manual checks", "Clean reviews merge on their own; you tick the checks tests can't reach."],
];

/** Reads `key = value` lines into {"section.key": value} (docs/config.md's simple format). */
function parseToml(toml) {
  const out = {};
  let sec = "";
  for (const line of String(toml || "").split("\n")) {
    const s = line.match(/^\s*\[([^\]]+)\]/);
    if (s) { sec = s[1].trim(); continue; }
    const kv = line.match(/^\s*([A-Za-z0-9_-]+)\s*=\s*(?:"((?:[^"\\]|\\.)*)"|([^#\s]+))/);
    if (kv) out[sec ? `${sec}.${kv[1]}` : kv[1]] = kv[2] != null ? kv[2].replace(/\\(.)/g, "$1") : kv[3];
  }
  return out;
}

const roleList = (v) => String(v || "").split(",").map((s) => s.trim().toLowerCase()).filter(Boolean);
/** Known roles in docs order, then any others as written. */
function normRoles(v) {
  const list = roleList(v);
  const known = ROLES.map(([k]) => k).filter((k) => list.includes(k));
  return [...known, ...list.filter((k) => !ROLE_LABEL[k])].join(", ");
}
/** The form's values: defaults, then what hive.toml has, all as strings. */
function formFrom(values) {
  const f = { ...SETTING_DEFAULTS };
  for (const [k, v] of Object.entries(values || {})) if (k in f) f[k] = v == null ? "" : String(v);
  f["roles.enabled"] = normRoles(f["roles.enabled"]);
  return f;
}
function changedKeys(st) {
  return Object.keys(st.form).filter((k) => st.form[k] !== st.orig[k]);
}
const presetKeys = () => Object.keys(SETTING_DEFAULTS).filter((k) => PRESET_SECTIONS.includes(k.split(".")[0]));
/** What to keep when a changed hive.toml is loaded: after a fill, all the preset set, or a file that
    has since turned conveyor on would keep it on under a form filled from Careful. */
function editsToKeep(st) {
  return { keys: [...new Set([...changedKeys(st), ...(st.filled ? presetKeys() : [])])], form: { ...st.form } };
}

/** Whether the project's hive.toml has `[workflow] approve_plans = "yes"`; unreadable reads as no. */
async function approvePlans(name) {
  try {
    const r = await getJSON(`/api/projects/${enc(name)}/settings`);
    return (r.values || {})["workflow.approve_plans"] === "yes";
  } catch {
    return false;
  }
}

async function loadSettings(keepEdits) {
  const name = S.name;
  const prev = S.settings && S.settings.name === name ? S.settings : null;
  const st = {
    name, loading: true, error: null, toml: "", etag: null, orig: {}, form: {},
    presets: prev ? prev.presets : null, presetErr: prev ? prev.presetErr : null,
    // Picked in the list, and the one the form was last filled from: picking alone changes nothing.
    preset: keepEdits && prev ? prev.preset : "", filled: keepEdits && prev ? prev.filled : "",
    saving: false, msg: null, conflict: false,
  };
  S.settings = st;
  renderSettings();
  if (!st.presets) {
    getJSON("/api/presets").then((p) => { st.presets = p; },
      (e) => { st.presetErr = e.message; }).then(() => { if (S.settings === st) keepFocus(renderSettings); });
  }
  try {
    const r = await getJSON(`/api/projects/${enc(name)}/settings`);
    if (S.settings !== st) return;
    st.toml = r.toml || "";
    st.etag = r.etag;
    st.orig = formFrom(r.values && Object.keys(r.values).length ? r.values : parseToml(r.toml));
    st.form = { ...st.orig };
    if (keepEdits) {
      for (const k of keepEdits.keys) st.form[k] = keepEdits.form[k];
      const n = changedKeys(st).length;
      st.msg = { ok: true, text: n ? `Loaded the new hive.toml and kept your ${plural(n, "change")}. Check, then Save.`
        : "Loaded the new hive.toml. It already has your changes." };
    }
  } catch (e) {
    if (S.settings !== st) return;
    st.error = e.status === 404 && /^404/.test(e.message) ? "This hived can't read settings yet (404). Update hived."
      : e.status === 404 ? `No project “${name}” in hived (${e.message}).` : `Can't load settings: ${e.message}`;
  }
  st.loading = false;
  keepFocus(renderSettings);
}

async function saveSettings() {
  const st = S.settings;
  const keys = changedKeys(st);
  if (!keys.length || st.saving) return;
  for (const k of keys) {
    const range = NUMBER_KEYS[k];
    if (!range) continue;
    const n = Number(st.form[k]);
    if (!Number.isInteger(n) || n < range[0] || n > range[1]) {
      st.msg = { ok: false, text: `${LABEL_OF[k] || k} must be a whole number from ${range[0]} to ${range[1]}.` };
      keepFocus(renderSettings);
      return;
    }
  }
  const values = Object.fromEntries(keys.map((k) => [k, NUMBER_KEYS[k] ? Number(st.form[k]) : st.form[k]]));
  st.saving = true;
  st.msg = null;
  keepFocus(renderSettings);
  try {
    await send("PUT", `/api/projects/${enc(st.name)}/settings`, { values, etag: st.etag });
    if (S.settings !== st) return;
    await loadSettings();
    S.settings.msg = { ok: true, text: `Saved ${plural(keys.length, "setting")} to hive.toml. Commit that file: merges wait while it has uncommitted changes, and new sessions start from the commit.` };
    keepFocus(renderSettings);
    return;
  } catch (e) {
    if (S.settings !== st) return;
    st.conflict = e.status === 409;
    st.msg = { ok: false, text: e.status === 409
      ? "hive.toml changed since this page read it (an agent or an editor saved it). Nothing was saved."
      : `Not saved: ${errText(e)}` };
  }
  st.saving = false;
  keepFocus(renderSettings);
}

// What hived calls `merges_ask`, the other way round: with these a clean review is merged unasked.
const mergesUnasked = (f) => f["workflow.needs_you"] === "failures" || f["workflow.needs_you"] === "manual-checks";

/** With conveyor on and hands-off: what the form's values would run without asking, and what still asks. */
function unaskedText(f) {
  if (f["organiser.conveyor"] !== "on" || f["organiser.autonomy"] !== "hands-off") return "";
  const merges = mergesUnasked(f);
  const runs = ["starts"];
  if (merges) {
    runs.push("is merged");
    if (f["organiser.push_after_merge"] === "yes") runs.push("is pushed");
    if (f["organiser.archive_after_merge"] === "yes") runs.push("is archived");
  }
  const last = runs.pop();
  const list = runs.length ? `${runs.join(", ")} and ${last}` : last;
  return [
    `With these settings, every task ${list} without asking you.`,
    merges ? "" : "You still approve each merge.",
    f["workflow.approve_plans"] === "yes" ? "You still approve each plan." : "",
    `It still asks about ${ALWAYS_ASKS}, and checks only you can do.`,
  ].filter(Boolean).join(" ");
}

/** A warning while the form's values would merge with no check to catch a bad change. Never blocks Save. */
function noCheckText(f) {
  if (!mergesUnasked(f) || String(f["checks.on_stop"]).trim()) return "";
  return "Warning: no check is set, so nothing would catch a bad change before it is merged. Add one under Checks, “Before an agent stops”.";
}

/** What filling the form from a preset switched off, so leaving Autonomous is seen to work. */
function turnedOffText(before, after) {
  const off = [];
  if (before["organiser.conveyor"] === "on" && after["organiser.conveyor"] !== "on") off.push("Conveyor");
  if (before["organiser.push_after_merge"] === "yes" && after["organiser.push_after_merge"] !== "yes") off.push("Push after merge");
  const said = off.length ? [`Turned off in the form: ${off.join(" and ")}.`] : [];
  if (before["organiser.autonomy"] !== "careful" && after["organiser.autonomy"] === "careful") {
    said.push("How much runs unasked is back to Careful (only low-risk tasks).");
  }
  return said.join(" ");
}

function applyPreset() {
  const st = S.settings;
  const p = (st.presets || []).find((x) => x.name === st.preset);
  if (!p) return;
  const vals = parseToml(p.toml);
  const before = { ...st.form };
  for (const k of presetKeys()) st.form[k] = k in vals ? String(vals[k]) : SETTING_DEFAULTS[k];
  st.filled = p.name;
  st.form["roles.enabled"] = normRoles(st.form["roles.enabled"]);
  const off = turnedOffText(before, st.form);
  st.msg = { ok: true, text: `Filled roles, involvement and parallel work from “${p.title}”. ${off ? `${off} ` : ""}Your checks and files are unchanged. Review, then Save.` };
  st.conflict = false;
  keepFocus(renderSettings);
}

const LABEL_OF = {
  "checks.max_stop_retries": "Retries", "organiser.max_children": "Tasks at once",
};

function setForm(k, v, redrawAll, input) {
  S.settings.form[k] = v;
  if (input) input.closest(".field").classList.toggle("changed", v !== S.settings.orig[k]);
  if (S.settings.msg && S.settings.msg.ok) S.settings.msg = null;
  if (redrawAll) keepFocus(renderSettings);
  else renderSaveBar();
}

function yesNo(k, label, hint) {
  const f = S.settings.form;
  return h("label", { class: "switch-row" },
    h("input", { type: "checkbox", checked: f[k] === "yes", "data-fk": `set:${k}`, onchange: (e) => setForm(k, e.target.checked ? "yes" : "no", true) }),
    h("span", null, h("span", { class: "lbl" }, label), hint ? h("span", { class: "hint" }, hint) : null),
    f[k] !== "yes" && f[k] !== "no" ? h("span", { class: "badge warn" }, `now “${f[k]}”`) : null);
}
function textField(k, label, hint, attrs) {
  const changed = S.settings.form[k] !== S.settings.orig[k];
  return h("label", { class: `field${changed ? " changed" : ""}` },
    h("span", { class: "lbl" }, label),
    h("input", {
      type: "text", value: S.settings.form[k], "data-fk": `set:${k}`, spellcheck: "false",
      oninput: (e) => setForm(k, e.target.value, false, e.target),
      ...attrs,
    }),
    hint ? h("span", { class: "hint" }, hint) : null);
}

function renderSaveBar() {
  const bar = $("savebar");
  if (!bar) return;
  const st = S.settings;
  const n = st.loading || st.error ? 0 : changedKeys(st).length;
  // Said twice, in the Checks panel and beside Save; here so it follows the form as it is typed.
  const warn = st.loading || st.error ? "" : noCheckText(st.form);
  const inForm = $("nocheck");
  if (inForm) { inForm.textContent = warn; inForm.hidden = !warn; }
  put(bar,
    warn ? h("div", { class: "act-msg bad savebar-warn" }, warn) : null,
    h("div", { class: "savebar-msg" },
      st.msg ? h("span", { class: `act-msg ${st.msg.ok ? "ok" : "bad"}`, role: st.msg.ok ? "status" : "alert" }, st.msg.ok ? `✓ ${st.msg.text}` : st.msg.text) : null,
      st.conflict ? h("button", { class: "btn", type: "button", onclick: () => loadSettings(editsToKeep(st)) }, "Load the new file, keep my changes") : null,
      n ? h("span", { class: "muted" }, `${plural(n, "unsaved change")}`) : null,
      !st.msg && !n && !st.loading && !st.error ? h("span", { class: "faint" }, "No changes") : null),
    h("div", { class: "act-row" },
      h("button", { class: "btn quiet", type: "button", disabled: !n || st.saving, onclick: () => { st.form = { ...st.orig }; st.filled = ""; st.msg = null; st.conflict = false; keepFocus(renderSettings); } }, "Discard"),
      h("button", { class: "btn primary", type: "button", disabled: !n || st.saving || st.conflict, onclick: saveSettings }, st.saving ? "Saving…" : "Save")));
}

function renderSettings() {
  if (S.mode !== "settings") return;
  renderHeader();
  const main = $("main");
  const st = S.settings;
  if (!st || st.loading && !st.etag) {
    main.replaceChildren(h("p", { class: "muted pad" }, "Loading settings…"));
    return;
  }
  if (st.error) {
    main.replaceChildren(h("div", { class: "settings" }, h("h2", null, "Settings"), h("div", { class: "act-msg bad" }, st.error),
      h("p", null, h("button", { class: "btn", type: "button", onclick: () => loadSettings() }, "Try again"))));
    return;
  }
  const f = st.form;
  const enabled = new Set(roleList(f["roles.enabled"]));
  const unknownRoles = [...enabled].filter((r) => !ROLE_LABEL[r]);
  const preset = (st.presets || []).find((p) => p.name === st.preset);
  const unasked = unaskedText(f);
  const needsOpts = NEEDS_YOU.some(([v]) => v === f["workflow.needs_you"]) ? NEEDS_YOU
    : [...NEEDS_YOU, [f["workflow.needs_you"], `“${f["workflow.needs_you"]}”`, "Set by hand; hive doesn't know this value."]];

  main.replaceChildren(h("div", { class: "settings" },
    h("div", { class: "set-head" },
      h("h1", null, "Settings"),
      h("p", { class: "muted" }, "A friendly editor for ", h("span", { class: "mono" }, "hive.toml"), " in the project's main checkout. Saving changes only the keys you changed; comments and other keys stay.")),

    h("section", { class: "panel preset", "aria-label": "Presets" },
      h("h2", null, "Start from a preset"),
      st.presetErr ? h("p", { class: "faint small" }, `Presets unavailable: ${st.presetErr}`)
        : !st.presets ? h("p", { class: "muted small" }, "Loading presets…")
          : h("div", { class: "preset-row" },
            h("select", { "aria-label": "Preset", "data-fk": "set:preset", onchange: (e) => { st.preset = e.target.value; keepFocus(renderSettings); } },
              h("option", { value: "", selected: !preset }, "Choose a preset…"),
              st.presets.map((p) => h("option", { value: p.name, selected: p.name === st.preset }, p.title))),
            h("button", { class: "btn", type: "button", disabled: !preset, onclick: applyPreset }, "Fill the form"),
            preset ? h("p", { class: "hint" }, preset.summary) : null,
            preset && st.filled !== preset.name ? h("p", { id: "notfilled", class: "hint" }, "Not applied yet: press “Fill the form”, then Save.") : null),
      unasked ? h("p", { id: "unasked", class: "unasked" }, unasked) : null),

    h("section", { class: "panel", "aria-label": "Roles" },
      h("h2", null, "Roles"),
      h("p", { class: "hint" }, "Which roles work on this project, and how senior each one is. Lead runs on opus, Senior and Junior on lighter models."),
      h("div", { class: "roles" }, ROLES.map(([k, label, does]) => {
        const on = enabled.has(k);
        const lk = `roles.${k}`;
        return h("div", { class: `role-row${on ? "" : " off"}` },
          h("label", { class: "role-on" },
            h("input", {
              type: "checkbox", checked: on, "data-fk": `set:role:${k}`,
              onchange: (e) => {
                const next = new Set(roleList(f["roles.enabled"]));
                if (e.target.checked) next.add(k); else next.delete(k);
                setForm("roles.enabled", normRoles([...next].join(", ")), true);
              },
            }),
            h("span", null, h("span", { class: "lbl" }, label), h("span", { class: "hint" }, does))),
          h("select", {
            "aria-label": `${label} level`, disabled: !on, "data-fk": `set:${lk}`,
            onchange: (e) => setForm(lk, e.target.value, true),
          }, [...new Set([...LEVELS, f[lk]])].map((l) => h("option", { value: l, selected: l === f[lk] }, cap(l)))));
      })),
      unknownRoles.length ? h("p", { class: "faint small" }, `Also enabled, unknown to hive: ${unknownRoles.join(", ")}`) : null),

    h("section", { class: "panel", "aria-label": "When to involve you" },
      h("h2", null, "When to involve you"),
      h("div", { class: "choices", role: "radiogroup", "aria-label": "When to involve you" }, needsOpts.map(([v, label, hint]) =>
        h("label", { class: `choice${f["workflow.needs_you"] === v ? " on" : ""}` },
          h("input", { type: "radio", name: "needs_you", value: v, checked: f["workflow.needs_you"] === v, "data-fk": `set:needs:${v}`, onchange: () => setForm("workflow.needs_you", v, true) }),
          h("span", null, h("span", { class: "lbl" }, label), h("span", { class: "hint" }, hint))))),
      yesNo("workflow.approve_plans", "Approve plans", "You sign off a new board before building starts."),
      h("label", { class: "switch-row" },
        h("input", {
          type: "checkbox", checked: f["workflow.design_review"] === "ui-tasks", "data-fk": "set:workflow.design_review",
          disabled: !enabled.has("designer"),
          onchange: (e) => setForm("workflow.design_review", e.target.checked ? "ui-tasks" : "no", true),
        }),
        h("span", null, h("span", { class: "lbl" }, "Design review"),
          h("span", { class: "hint" }, enabled.has("designer") ? "The Designer checks tasks with UI against the design." : "Needs the Designer role on."))),
    ),

    h("section", { class: "panel", "aria-label": "Parallel work" },
      h("h2", null, "Parallel work"),
      h("label", { class: `field narrow${f["organiser.max_children"] !== st.orig["organiser.max_children"] ? " changed" : ""}` },
        h("span", { class: "lbl" }, "Tasks at once"),
        h("input", {
          type: "number", min: 1, max: 32, step: 1, value: f["organiser.max_children"], "data-fk": "set:organiser.max_children",
          oninput: (e) => setForm("organiser.max_children", e.target.value, false, e.target),
        }),
        h("span", { class: "hint" }, "How many task sessions the organiser runs at once.")),
      h("label", { class: "switch-row" },
        h("input", {
          type: "checkbox", checked: f["organiser.overlap"] === "rebase", "data-fk": "set:organiser.overlap",
          onchange: (e) => setForm("organiser.overlap", e.target.checked ? "rebase" : "refuse", true),
        }),
        h("span", null, h("span", { class: "lbl" }, "Let overlapping tasks run at once"),
          h("span", { class: "hint" }, "Tasks that change the same files run side by side and are rebased at merge. Serial files still run one at a time.")),
        f["organiser.overlap"] !== "rebase" && f["organiser.overlap"] !== "refuse" ? h("span", { class: "badge warn" }, `now “${f["organiser.overlap"]}”`) : null),
      yesNo("organiser.archive_after_merge", "Archive sessions after merge", "Task sessions are archived once their branch is merged."),
      h("label", { class: "switch-row" },
        h("input", {
          type: "checkbox", checked: f["organiser.conveyor"] === "on", "data-fk": "set:organiser.conveyor",
          onchange: (e) => setForm("organiser.conveyor", e.target.checked ? "on" : "off", true),
        }),
        h("span", null, h("span", { class: "lbl" }, "Conveyor"),
          h("span", { class: "hint" }, "Tasks that “How much runs unasked” allows then start, merge and archive without asking you. The rest still wait for you.")),
        f["organiser.conveyor"] !== "on" && f["organiser.conveyor"] !== "off" ? h("span", { class: "badge warn" }, `now “${f["organiser.conveyor"]}”`) : null),
      h("div", { class: "autonomy" },
        h("span", { class: "lbl" }, "How much runs unasked"),
        AUTONOMY.some(([v]) => v === f["organiser.autonomy"]) ? null : h("span", { class: "badge warn" }, `now “${f["organiser.autonomy"]}”`),
        f["organiser.conveyor"] === "on" ? null : h("span", { class: "hint" }, "Only used by conveyor"),
        h("div", { class: "choices", role: "radiogroup", "aria-label": "How much runs unasked" }, AUTONOMY.map(([v, label, hint]) =>
          h("label", { class: `choice${f["organiser.autonomy"] === v ? " on" : ""}` },
            h("input", { type: "radio", name: "autonomy", value: v, checked: f["organiser.autonomy"] === v, "data-fk": `set:autonomy:${v}`, onchange: () => setForm("organiser.autonomy", v, true) }),
            h("span", null, h("span", { class: "lbl" }, label), h("span", { class: "hint" }, hint))))),
        h("span", { class: "hint" }, `Whatever you pick, hive always asks about ${ALWAYS_ASKS}.`)),
      yesNo("organiser.push_after_merge", "Push after merge", "Only used by conveyor.")),

    h("section", { class: "panel", "aria-label": "Checks" },
      h("h2", null, "Checks"),
      textField("checks.on_edit", "After each edit", "Fast: formatting. Runs after every file edit.", { class: "mono", placeholder: "cargo fmt --all" }),
      textField("checks.on_stop", "Before an agent stops", "Lint and tests. Must pass before an agent can finish.", { class: "mono", placeholder: "cargo clippy … && cargo test" }),
      h("div", { id: "nocheck", class: "act-msg bad", hidden: true }),
      h("label", { class: `field narrow${f["checks.max_stop_retries"] !== st.orig["checks.max_stop_retries"] ? " changed" : ""}` },
        h("span", { class: "lbl" }, "Retries"),
        h("input", {
          type: "number", min: 0, max: 20, step: 1, value: f["checks.max_stop_retries"], "data-fk": "set:checks.max_stop_retries",
          oninput: (e) => setForm("checks.max_stop_retries", e.target.value, false, e.target),
        }),
        h("span", { class: "hint" }, "How many times the gate sends an agent back before it gives up and asks you."))),

    h("section", { class: "panel", "aria-label": "Serial files" },
      h("h2", null, "Serial files"),
      textField("project.serial_files", "Files only one task may change at a time", "Comma-separated, usually manifests and lock files.", { class: "mono", placeholder: "package.json, package-lock.json" })),

    h("details", { class: "panel raw" },
      h("summary", null, "hive.toml as saved"),
      h("pre", { class: "mono" }, st.toml || "(empty)")),

    h("div", { id: "savebar", class: "savebar" }),
  ));
  renderSaveBar();
}

// ---------- start ----------

function renderProjectsTick() { if (S.route.view === "projects") renderProjects(); }
/** A held redraw may run after the view changed: only while the board is on the page. */
function renderTimes() {
  if (S.mode === "project" && S.tl) tlLive();
  if (S.mode === "project" && $("board")) { renderNeeds(); renderDecided(); renderBoard(); renderAgents(); }
}

$("scrim").addEventListener("click", closeDrawer);
document.addEventListener("keydown", (e) => { if (e.key === "Escape" && S.route.task) closeDrawer(); });
window.addEventListener("hashchange", onRoute);
// Times ("12m") and the projects list go stale; redraw them now and then.
setInterval(() => {
  if (S.route.view === "projects") loadProjects().then(() => whenIdle(renderProjectsTick));
  else if (S.mode === "project" && S.state) whenIdle(renderTimes);
}, 15000);

// ---------- footer: the serving build (T19) ----------

/** "hived 0.1.0 · abc1234 · started 14:20:07 (2h)": which hived serves this page. A newer build
 *  takes the port over from an older one, so this changes after an upgrade; re-read now and then. */
async function loadBuild() {
  let foot = $("build");
  if (!foot) {
    foot = h("footer", { id: "build", class: "build-foot muted mono", "aria-label": "Serving build" });
    document.body.append(foot);
  }
  try {
    const b = await getJSON("/api/build");
    const started = b.started ? `started ${new Date(b.started).toLocaleString([], { hour12: false })} (${since(b.started)})` : "";
    put(foot,
      h("span", { title: `schema ${b.schema}, pid ${b.pid}` }, `hived ${b.version}`),
      " · ", h("span", { title: "git commit" }, b.commit),
      started ? [" · ", h("span", { title: b.started }, started)] : null);
    foot.hidden = false;
  } catch (_) {
    foot.hidden = true; // an older hived without /api/build, or ?demo
  }
}
loadBuild();
setInterval(loadBuild, 15000);

// ?demo: fake the v2 routes in the page (demo.js) for trying the dashboard without them.
if (new URLSearchParams(location.search).has("demo")) {
  const s = document.createElement("script");
  s.src = "/assets/demo.js";
  s.onload = s.onerror = () => onRoute();
  document.head.append(s);
} else {
  onRoute();
}
