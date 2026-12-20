// hive dashboard (docs/components/dashboard.md). Read-only, no build step.
// Routes: #/ projects · #/p/<project> board · #/p/<project>/t/<task> task detail.
// Live: the project's state from GET /api/projects/{p}, then new events from the
// server-sent stream; each event is added to the log and the state is fetched again.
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
const MAX_EVENTS = 1000;

const S = {
  route: { view: "projects" },
  projects: [],
  name: null,       // project shown
  state: null,      // its ProjectState
  events: [],       // oldest first, by id
  lastId: 0,
  es: null,         // EventSource
  refreshTimer: null,
  filter: { task: "", agent: "", kind: "" },
};

// ---------- small helpers ----------

function h(tag, attrs, ...kids) {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs || {})) {
    if (v == null || v === false) continue;
    if (k === "class") el.className = v;
    else if (k.startsWith("on")) el.addEventListener(k.slice(2), v);
    else if (k === "dataset") Object.assign(el.dataset, v);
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

function banner(msg) {
  const b = $("banner");
  b.hidden = !msg;
  b.textContent = msg || "";
}

function setLive(mode) {
  const el = $("live");
  el.className = "live " + (mode === "live" ? "on" : mode === "wait" ? "wait" : "");
  el.querySelector("span").textContent = mode === "live" ? "live" : mode === "wait" ? "reconnecting" : "offline";
}

// ---------- routing ----------

function parseRoute() {
  const parts = location.hash.replace(/^#\/?/, "").split("/").map(decodeURIComponent);
  if (parts[0] === "p" && parts[1]) return { view: "project", name: parts[1], task: parts[2] === "t" ? parts[3] : null };
  return { view: "projects" };
}
const projectHref = (name) => `#/p/${encodeURIComponent(name)}`;
const taskHref = (name, id) => `${projectHref(name)}/t/${encodeURIComponent(id)}`;
function openTask(id) { location.hash = taskHref(S.name, id); }

async function onRoute() {
  S.route = parseRoute();
  if (S.route.view === "projects") {
    closeStream();
    S.name = null;
    S.state = null;
    await loadProjects();
    renderProjects();
  } else if (S.route.name !== S.name) {
    closeStream();
    S.name = S.route.name;
    S.state = null;
    S.events = [];
    S.lastId = 0;
    S.filter = { task: "", agent: "", kind: "" };
    buildProjectSkeleton();
    loadProjects().then(renderHeader);
    await refresh();
    openStream();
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
  if (!name) return;
  try {
    const st = await getJSON(`/api/projects/${encodeURIComponent(name)}`);
    if (name !== S.name) return;
    S.state = st;
    mergeEvents(st.events, false);
    banner(null);
  } catch (e) {
    if (name !== S.name) return;
    banner(e.status === 404 ? `No project “${name}” in hived.` : `Can't reach hived: ${e.message}`);
  }
  renderProject();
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

function openStream() {
  closeStream();
  if (!S.state) return;
  const url = `/api/projects/${encodeURIComponent(S.name)}/stream?after=${S.lastId}`;
  const es = new EventSource(url);
  S.es = es;
  es.onopen = () => setLive("live");
  es.onerror = () => setLive(es.readyState === EventSource.CLOSED ? "off" : "wait");
  es.onmessage = (m) => {
    let ev;
    try { ev = JSON.parse(m.data); } catch (_) { return; }
    if (mergeEvents([ev], true).length) {
      renderLog();
      renderDrawer();
      scheduleRefresh();
    }
  };
}
function closeStream() {
  if (S.es) S.es.close();
  S.es = null;
  setLive("off");
}

// ---------- derived ----------

const tasksById = () => new Map((S.state?.tasks || []).map((t) => [t.id, t]));
const eventsFor = (id) => S.events.filter((e) => e.task === id);
function lastOf(id, kind) {
  for (let i = S.events.length - 1; i >= 0; i--) {
    const e = S.events[i];
    if (e.task === id && e.kind === kind) return e;
  }
  return null;
}
const findings = (id) => eventsFor(id).filter((e) => e.kind === "review.finding");
const agentOn = (id) => (S.state?.agents || []).find((a) => a.task === id);

function summary(e) {
  const d = e.data || {};
  switch (e.kind) {
    case "task.stage": return `${STAGE_LABEL[d.from] || d.from} → ${STAGE_LABEL[d.to] || d.to}${d.reason ? ` · ${d.reason}` : ""}`;
    case "task.claim": return `claimed${e.agent ? ` by ${e.agent}` : ""}${e.branch ? ` on ${e.branch}` : ""}`;
    case "task.release": return "released";
    case "gate.run": {
      const gaveUp = d.result === "fail" && d.attempt > d.max;
      return `gate ${d.result}${gaveUp ? ", gave up" : ""} · attempt ${d.attempt} of ${d.max} · ${Math.round(d.seconds)}s`;
    }
    case "review.finding": return `${d.severity} · ${d.file}: ${d.summary}`;
    case "question.open": return `${d.id} asked: ${d.text}`;
    case "question.answered": return `${d.id} answered: ${d.text}`;
    case "needs-you": return `needs you: ${REASON_LABEL[d.reason] || d.reason}`;
    case "agent.start": return `${d.role} started${d.model ? ` (${d.model})` : ""}`;
    case "agent.stop": return `${d.role} stopped`;
    case "session.start": return `session started${d.source ? ` (${d.source})` : ""}${d.model ? ` · ${d.model}` : ""}`;
    case "session.end": return `session ended${d.reason ? ` (${d.reason})` : ""}`;
    case "tool.use": return d.tool || "tool";
    default: return "";
  }
}
function kindClass(e) {
  if (e.kind === "gate.run") return e.data?.result === "pass" ? "k-gate-pass" : "k-gate-fail";
  if (e.kind === "needs-you") return "k-needs";
  if (e.kind.startsWith("task.")) return "k-task";
  if (e.kind === "review.finding") return "k-review";
  if (e.kind.startsWith("question.")) return "k-question";
  if (e.kind.startsWith("agent.")) return "k-agent";
  return "";
}

// ---------- header ----------

function renderHeader() {
  const crumb = $("crumb");
  crumb.replaceChildren();
  const sum = $("summary");
  sum.replaceChildren();
  $("live").hidden = S.route.view !== "project";
  if (S.route.view !== "project") {
    document.title = "hive";
    return;
  }
  const names = S.projects.map((p) => p.name);
  if (!names.includes(S.name)) names.push(S.name);
  crumb.append(
    h("span", { class: "faint" }, "/"),
    h("select", { "aria-label": "Project", onchange: (ev) => { location.hash = projectHref(ev.target.value); } },
      names.map((n) => h("option", { value: n, selected: n === S.name }, n))),
  );
  document.title = `${S.name} · hive`;
  if (!S.state) return;
  const agents = S.state.agents.length;
  const needs = S.state.needs_you.length;
  sum.append(
    h("b", null, String(agents)), ` ${agents === 1 ? "agent" : "agents"} active · `,
    needs
      ? h("span", { class: "needs-count" }, h("b", { class: "needs-count" }, String(needs)), ` need${needs === 1 ? "s" : ""} you`)
      : "nothing needs you",
  );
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
  $("main").replaceChildren(
    h("section", { id: "needs", class: "needs calm", "aria-label": "Needs you" }),
    h("section", { "aria-label": "Board" }, h("h2", null, "Board"), h("div", { id: "board", class: "board" })),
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
  if (S.route.view !== "project" || !$("board")) return;
  renderNeeds();
  renderBoard();
  renderAgents();
  renderLog();
  renderDrawer();
}

function renderNeeds() {
  const el = $("needs");
  const items = S.state?.needs_you || [];
  const byId = tasksById();
  if (!items.length) {
    el.className = "needs calm";
    el.replaceChildren(h("h2", null, "✓ Nothing needs you"));
    return;
  }
  el.className = "needs";
  el.replaceChildren(
    h("h2", null, `Needs you · ${items.length}`),
    h("div", { class: "needs-items" }, items.map((n) => {
      const t = n.task ? byId.get(n.task) : null;
      const what = t ? `${t.id} ${t.title}` : n.task || n.question || "";
      return h("button", { class: "need", type: "button", disabled: !n.task, onclick: () => n.task && openTask(n.task) },
        h("div", { class: "row" },
          h("span", { class: "reason" }, REASON_LABEL[n.reason] || n.reason),
          h("span", { class: "what" }, what),
          h("span", { class: "age", title: n.since }, ago(n.since))),
        h("div", { class: "detail" }, n.detail));
    })),
  );
}

function cardMeta(t) {
  const bits = [];
  const ag = agentOn(t.id);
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
    if (t.ready) extra.push(h("span", { class: "badge ok" }, "ready"));
    else {
      const byId = tasksById();
      const waiting = t.depends.filter((d) => byId.get(d)?.stage !== "done");
      if (waiting.length) extra.push(h("span", null, `waits on ${waiting.join(", ")}`));
    }
  }
  if (t.stage === "verifying" || t.stage === "building") {
    const g = lastOf(t.id, "gate.run");
    if (g && g.data) {
      const d = g.data;
      if (t.stage === "verifying") extra.push(h("span", null, `gate ${d.attempt} of ${d.max}`));
      else if (d.result === "fail") extra.push(h("span", { class: "badge bad" }, `gate failed ${d.attempt}/${d.max}`));
    } else if (t.stage === "verifying") extra.push(h("span", null, "gate running"));
  }
  if (t.stage === "review") {
    const n = findings(t.id).length;
    extra.push(h("span", null, n ? plural(n, "finding") : "no findings yet"));
  }
  if (t.stage === "blocked" && t.blocked_reason) extra.push(h("span", { class: "badge bad" }, t.blocked_reason));
  if (t.stage === "needs-you") {
    const n = (S.state.needs_you || []).find((x) => x.task === t.id);
    if (n) extra.push(h("span", { class: "badge warn" }, REASON_LABEL[n.reason] || n.reason));
  }
  const checks = t.done_when || [];
  if (checks.length && t.stage !== "done" && t.stage !== "planned") {
    const done = checks.filter((c) => c.done).length;
    extra.push(h("span", { title: "done-when items ticked" }, `☑ ${done}/${checks.length}`));
  }
  return [bits, line2, extra].filter((l) => l.length).map((l) => h("div", { class: "meta" }, l));
}

function renderBoard() {
  const board = $("board");
  const tasks = S.state?.tasks || [];
  const by = Object.fromEntries(STAGES.map((s) => [s, []]));
  for (const t of tasks) (by[t.stage] || (by[t.stage] = [])).push(t);
  const cols = STAGES.filter((s) => ALWAYS.has(s) || by[s].length);
  board.replaceChildren(...cols.map((s) =>
    h("div", { class: `col${by[s].length ? "" : " is-empty"}`, dataset: { stage: s } },
      h("div", { class: "col-head" }, h("span", { class: "dot" }), STAGE_LABEL[s], h("span", { class: "n" }, String(by[s].length))),
      by[s].length
        ? h("div", { class: "cards" }, by[s].map((t) =>
          h("button", { class: "card", type: "button", dataset: { stage: t.stage }, onclick: () => openTask(t.id) },
            h("div", { class: "title" }, h("span", { class: "id" }, t.id), t.title),
            cardMeta(t))))
        : h("div", { class: "col-empty" }, "—"))));
}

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

function closeDrawer() { location.hash = projectHref(S.name); }

function renderDrawer() {
  const drawer = $("drawer");
  const scrim = $("scrim");
  const id = S.route.view === "project" ? S.route.task : null;
  const t = id && S.state ? tasksById().get(id) : null;
  drawer.hidden = scrim.hidden = !id;
  if (!id) return;
  if (!t) {
    drawer.replaceChildren(h("button", { class: "close", type: "button", onclick: closeDrawer }, "Close"),
      h("h1", null, id), h("p", { class: "muted" }, S.state ? "No such task in this project." : "Loading…"));
    return;
  }
  const ag = agentOn(t.id);
  const evs = eventsFor(t.id);
  const gates = evs.filter((e) => e.kind === "gate.run");
  const fs = evs.filter((e) => e.kind === "review.finding");
  const need = (S.state.needs_you || []).find((x) => x.task === t.id);
  const facts = [
    ["Stage", h("span", { class: "stage-pill", dataset: { stage: t.stage } }, STAGE_LABEL[t.stage]), ` · ${since(t.stage_since)}`],
    need && ["Needs you", h("span", { class: "reason" }, REASON_LABEL[need.reason] || need.reason), ` ${need.detail}`],
    t.blocked_reason && ["Blocked", t.blocked_reason],
    t.claim && ["Agent", h("span", { class: `level ${t.claim.level}` }, cap(t.claim.level)), ` ${t.claim.agent}${ag?.model ? ` · ${ag.model}` : ""} · claimed ${since(t.claim.since)}`],
    (t.claim?.branch || t.owner) && ["Branch", h("span", { class: "mono" }, t.claim?.branch || t.owner)],
    ["Spec", /^https?:\/\//.test(t.spec) ? h("a", { href: t.spec, target: "_blank", rel: "noopener" }, t.spec) : h("span", { class: "mono" }, t.spec || "—")],
    ["Depends", t.depends.length ? t.depends.map((d, i) => [i ? ", " : "", h("button", { class: "tasklink", type: "button", onclick: () => openTask(d) }, d)]) : "none"],
    ["Files", t.files.length ? h("span", { class: "mono" }, t.files.join(", ")) : "none"],
    t.stage === "planned" && ["Ready", t.ready ? h("span", { class: "badge ok" }, "ready") : "not yet"],
  ].filter(Boolean);

  put(drawer,
    h("button", { class: "close", type: "button", onclick: closeDrawer }, "Close"),
    h("div", { class: "mono muted" }, t.id),
    h("h1", null, t.title),
    h("dl", { class: "facts" }, facts.map(([k, ...v]) => [h("dt", null, k), h("dd", null, v)])),
    t.done_when.length ? h("section", null, h("h2", null, `Done when · ${t.done_when.filter((c) => c.done).length}/${t.done_when.length}`),
      h("ul", { class: "checks" }, t.done_when.map((c) => h("li", { class: c.done ? "done" : "" },
        h("span", { class: "box" }, c.done ? "[x]" : "[ ]"),
        h("span", { class: "text" }, c.text),
        c.manual && !c.done ? h("span", { class: "badge warn" }, "you") : null)))) : null,
    gates.length ? h("section", null, h("h2", null, "Gate runs"),
      h("ul", { class: "findings" }, gates.map((g) => h("li", { class: kindClass(g) },
        h("span", { class: `badge ${g.data.result === "pass" ? "ok" : "bad"}` }, g.data.result),
        ` attempt ${g.data.attempt} of ${g.data.max} · ${Math.round(g.data.seconds)}s · `,
        h("span", { class: "faint" }, since(g.ts)))))) : null,
    fs.length ? h("section", null, h("h2", null, `Review findings · ${fs.length}`),
      h("ul", { class: "findings" }, fs.map((f) => h("li", null,
        h("span", { class: `badge ${/block|high|crit/i.test(f.data.severity) ? "bad" : "plain"}` }, f.data.severity), " ",
        h("span", { class: "mono" }, f.data.file), ": ", f.data.summary)))) : null,
    h("section", null, h("h2", null, "Timeline"),
      evs.length
        ? h("ol", { class: "timeline" }, evs.map((e) => h("li", { class: kindClass(e) },
          h("time", { datetime: e.ts, title: e.ts }, clock(e.ts)),
          summary(e) || e.kind,
          e.agent ? h("span", { class: "faint" }, ` — ${e.agent}`) : null)))
        : h("p", { class: "muted" }, "No events for this task in the recent log.")),
  );
}

// ---------- start ----------

$("scrim").addEventListener("click", closeDrawer);
document.addEventListener("keydown", (e) => { if (e.key === "Escape" && S.route.task) closeDrawer(); });
window.addEventListener("hashchange", onRoute);
// Times ("12m") and the projects list go stale; redraw them now and then.
setInterval(() => {
  if (S.route.view === "projects") loadProjects().then(renderProjects);
  else if (S.state) { renderNeeds(); renderBoard(); renderAgents(); }
}, 15000);
onRoute();
