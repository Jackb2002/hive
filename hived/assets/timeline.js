// The Timeline view (docs/components/dashboard.md#timeline-t23): one lane per task, coloured by
// stage over time, built from the event log, with a replay.
// The first half (`TL`) is pure: range, stage history, lanes, axis, clustering, tooltip text. It
// touches no DOM, so hived/tests/http_timeline.rs runs it under node. The second half draws it
// and uses dashboard.js's helpers (h, put, S, getJSON, …), only when called.
"use strict";

const TL = (() => {
  const MIN = 60000, HOUR = 60 * MIN, DAY = 24 * HOUR;
  const QUIET = HOUR;       // a stretch this long with no events collapses
  const BREAK_PX = 32;
  const GATE_PX = 12;       // gates closer than this cluster
  const FIND_PX = 14;
  const TICK_PX = 80;
  const SHORT_PX = 4;       // the narrowest bar
  const MERGED_PX = 6;      // a run of short stages
  const STEPS = [1, 2, 5, 10, 15, 30].map((m) => m * MIN).concat([1, 2, 3, 6, 12].map((n) => n * HOUR), [DAY, 2 * DAY, 7 * DAY]);
  const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

  const pad = (n) => String(n).padStart(2, "0");
  const hhmm = (t) => { const d = new Date(t); return `${pad(d.getHours())}:${pad(d.getMinutes())}`; };
  const hhmmss = (t) => `${hhmm(t)}:${pad(new Date(t).getSeconds())}`;
  const day = (t) => { const d = new Date(t); return `${d.getDate()} ${MONTHS[d.getMonth()]}`; };
  const midnight = (t) => { const d = new Date(t); d.setHours(0, 0, 0, 0); return d.getTime(); };
  const nextMidnight = (t) => { const d = new Date(t); d.setHours(24, 0, 0, 0); return d.getTime(); };
  const sameDay = (a, b) => midnight(a) === midnight(b);
  /** `2026-12-21` in local time, as a date input takes it. */
  const dateValue = (t) => { const d = new Date(t); return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`; };
  const fromDateValue = (s) => {
    const m = /^(\d{4})-(\d\d)-(\d\d)$/.exec(s || "");
    if (!m) return NaN;
    const d = new Date(2000, 0, 1);
    d.setFullYear(+m[1], +m[2] - 1, +m[3]); // unlike new Date(y, …), keeps years before 100
    return d.getMonth() === +m[2] - 1 && d.getDate() === +m[3] ? d.getTime() : NaN;
  };

  function duration(ms) {
    const s = Math.max(0, Math.round(ms / 1000));
    if (s < 60) return `${s}s`;
    const m = Math.floor(s / 60);
    if (m < 60) return `${m}m`;
    const h = Math.floor(m / 60);
    if (h < 48) return m % 60 ? `${h}h ${m % 60}m` : `${h}h`;
    return h % 24 ? `${Math.floor(h / 24)}d ${h % 24}h` : `${h / 24}d`;
  }

  /** A break's length, to the nearest hour (or day): short enough for its narrow band. */
  const quiet = (ms) => (ms < 48 * HOUR ? `${Math.round(ms / HOUR)}h` : `${Math.round(ms / DAY)}d`);

  /** Events with a readable time, as {t, e}, by time then id. */
  function timed(events) {
    const out = [];
    for (const e of events) {
      const t = Date.parse(e.ts);
      if (!Number.isNaN(t)) out.push({ t, e });
    }
    return out.sort((a, b) => a.t - b.t || a.e.id - b.e.id);
  }

  /** {from, to} of a range: {kind: "day"|"run"|"since", since: ms}. `list` is from timed(). */
  function range(list, r, now) {
    const to = list.length ? Math.max(now, list[list.length - 1].t) : now;
    if (r.kind === "since") return { from: Math.min(r.since, to), to };
    if (r.kind === "run") {
      let from = list.length ? list[0].t : to - DAY;
      for (let i = list.length - 1; i > 0; i--) {
        if (list[i].t - list[i - 1].t >= QUIET) { from = list[i].t; break; }
      }
      return { from, to };
    }
    return { from: to - DAY, to };
  }

  const taskNumber = (id) => Number(String(id).replace(/\D+/g, "")) || 0;

  /**
   * One task's stage history clipped to [from, to]: [{stage, t0, t1, real0, real1, reason, key,
   * needs}]. `own` is the task's events from timed(), `snap` its row in the state (or undefined).
   */
  function stages(own, snap, from, to, logStart) {
    // Each removal ends a life; a task added again starts another.
    const lives = [[]];
    for (const x of own) {
      lives[lives.length - 1].push(x);
      if (x.e.kind === "task.removed") lives.push([]);
    }
    return lives.flatMap((life, i) => oneLife(life, i === lives.length - 1 ? snap : undefined, from, to, i ? life[0]?.t : logStart, i));
  }

  function oneLife(own, snap, from, to, start, n) {
    const moves = own.filter((x) => x.e.kind === "task.stage" && x.e.data && x.e.data.to);
    const added = own.find((x) => x.e.kind === "task.added");
    const removed = own.find((x) => x.e.kind === "task.removed")?.t ?? null;
    const born = added ? added.t : start;
    const first = n ? `init:${n}` : "init";
    // What it was doing before the first move we have, and since when.
    let cur = null;
    if (moves.length) {
      if (moves[0].e.data.from) cur = { stage: moves[0].e.data.from, real0: born, reason: null, key: first };
    } else if (snap) {
      const since = Date.parse(snap.stage_since);
      // The state knows when the stage began, even if that is before the log.
      cur = { stage: snap.stage, real0: Number.isNaN(since) ? born : added ? Math.max(added.t, since) : since, reason: null, key: first };
    }
    const all = [];
    for (const m of moves) {
      if (cur) all.push({ ...cur, real1: m.t });
      cur = { stage: m.e.data.to, real0: m.t, reason: m.e.data.reason || null, key: m.e.id };
    }
    if (cur) all.push({ ...cur, real1: null });
    const end = removed == null ? to : Math.min(to, removed);
    const needs = own.filter((x) => x.e.kind === "needs-you");
    const out = [];
    for (const s of all) {
      const t0 = Math.max(s.real0, from);
      const t1 = Math.min(s.real1 == null ? end : s.real1, end);
      if (t1 < t0 || s.real0 > to || (s.real1 != null && s.real1 <= from) || (removed != null && s.real0 >= removed)) continue;
      const seg = { ...s, real1: s.real1 == null && removed != null ? removed : s.real1, t0, t1 };
      // The needs-you event of a move carries its time, so both ends are included.
      if (s.stage === "needs-you") seg.needs = needs.filter((x) => x.t >= s.real0 && x.t <= (s.real1 == null ? end : s.real1));
      out.push(seg);
    }
    return out;
  }

  /**
   * What the range holds: {from, to, inRange, firstT, lanes}. A lane is {id, title, segs, gates,
   * finds}; `id` null is the "No task" lane (gate runs and findings without one), first.
   */
  function build({ events, tasks, range: r, now }) {
    const list = timed(events);
    const { from, to } = range(list, r, now);
    const logStart = list.length ? list[0].t : from;
    const byTask = new Map();
    const titles = new Map();
    const loose = { id: null, title: "No task", segs: [], gates: [], finds: [] };
    let inRange = 0;
    for (const x of list) {
      const { e, t } = x;
      const inside = t >= from && t <= to;
      if (inside) inRange++;
      if (e.task) {
        if (!byTask.has(e.task)) byTask.set(e.task, []);
        byTask.get(e.task).push(x);
        if ((e.kind === "task.added" || e.kind === "task.removed") && e.data?.title) titles.set(e.task, e.data.title);
      } else if (inside && e.kind === "gate.run") loose.gates.push(x);
      else if (inside && e.kind === "review.finding") loose.finds.push(x);
    }
    const snaps = new Map((tasks || []).map((t) => [t.id, t]));
    const lanes = [];
    for (const id of new Set([...snaps.keys(), ...byTask.keys()])) {
      const own = byTask.get(id) || [];
      const snap = snaps.get(id);
      const segs = stages(own, snap, from, to, logStart);
      const here = own.filter((x) => x.t >= from && x.t <= to);
      if (!here.length && !segs.some((s) => s.stage !== "done" && s.stage !== "backlog")) continue;
      lanes.push({
        id, segs,
        title: snap?.title || titles.get(id) || "",
        first: here.length ? here[0].t : Infinity,
        gates: here.filter((x) => x.e.kind === "gate.run"),
        finds: here.filter((x) => x.e.kind === "review.finding"),
      });
    }
    lanes.sort((a, b) => (a.first === b.first ? 0 : a.first < b.first ? -1 : 1) || taskNumber(a.id) - taskNumber(b.id));
    if (loose.gates.length || loose.finds.length) lanes.unshift(loose);
    return { from, to, inRange, firstT: list.length ? list[0].t : null, times: list.filter((x) => x.t >= from && x.t <= to).map((x) => x.t), lanes };
  }

  /**
   * The piecewise linear time axis over `width` px: {pieces: [{t0, t1, x0, x1, quiet}], x(t), t(x)}.
   * Quiet stretches become breaks of 32px, narrower when they would take over a third.
   */
  function axis(from, to, times, width) {
    const pieces = [];
    let start = from, prev = from;
    for (const t of [...times, to]) {
      if (t - prev >= QUIET) {
        if (prev > start || pieces.length) pieces.push({ t0: start, t1: prev, quiet: false });
        pieces.push({ t0: prev, t1: t, quiet: true });
        start = t;
      }
      prev = t;
    }
    if (to > start || !pieces.length) pieces.push({ t0: start, t1: to, quiet: false });
    const breaks = pieces.filter((p) => p.quiet).length;
    let active = pieces.length - breaks;
    let gap = breaks ? Math.min(BREAK_PX, width / 3 / breaks) : 0;
    // Nothing but quiet still leaves two thirds of the plot: the start gets a stretch of its own.
    if (!active) { pieces.unshift({ t0: from, t1: from, quiet: false }); active = 1; }
    const room = width - gap * breaks;
    // Every stretch of activity gets a little room, even a single event.
    const least = active ? Math.min(GATE_PX, room / active) : 0;
    const total = pieces.reduce((n, p) => n + (p.quiet ? 0 : p.t1 - p.t0), 0);
    const spare = room - least * active;
    let x = 0;
    for (const p of pieces) {
      p.x0 = x;
      x += p.quiet ? gap : least + (total ? spare * (p.t1 - p.t0) / total : spare / active);
      p.x1 = x;
    }
    /** The piece holding `v`, by the fields `a`/`b`. */
    const find = (v, b) => {
      let lo = 0, hi = pieces.length - 1;
      while (lo < hi) {
        const mid = (lo + hi) >> 1;
        if (v > pieces[mid][b]) lo = mid + 1; else hi = mid;
      }
      return pieces[lo];
    };
    const at = (v, p, a0, a1, b0, b1) => (p[a1] > p[a0] ? p[b0] + (p[b1] - p[b0]) * Math.min(1, Math.max(0, (v - p[a0]) / (p[a1] - p[a0]))) : p[b0]);
    return {
      pieces, width,
      x: (t) => at(t, find(t, "t1"), "t0", "t1", "x0", "x1"),
      t: (px) => at(px, find(px, "x1"), "x0", "x1", "t0", "t1"),
    };
  }

  /** Axis labels at least 80px apart: [{x, text}], dated at the start, at midnight and after breaks. */
  function ticks(ax) {
    const found = [];
    ax.pieces.forEach((p, i) => {
      if (p.quiet) return;
      found.push({ x: p.x0, t: p.t0, rank: i === 0 ? 0 : 2 });
      for (let m = nextMidnight(p.t0); m <= p.t1; m = nextMidnight(m)) found.push({ x: ax.x(m), t: m, rank: 1 });
      const perMs = (p.x1 - p.x0) / Math.max(1, p.t1 - p.t0);
      const step = STEPS.find((s) => s * perMs >= TICK_PX);
      if (!step || p.x1 - p.x0 < TICK_PX) return;
      const base = midnight(p.t0);
      for (let t = base + Math.ceil((p.t0 - base) / step) * step; t <= p.t1; t += step) found.push({ x: ax.x(t), t, rank: 3 });
    });
    found.sort((a, b) => a.rank - b.rank || a.x - b.x);
    const kept = [];
    for (const f of found) {
      if (f.x > ax.width - 40 && f.rank) continue;
      if (kept.every((k) => Math.abs(k.x - f.x) >= TICK_PX)) kept.push(f);
    }
    kept.sort((a, b) => a.x - b.x);
    return kept.map((k, i) => ({
      x: k.x, t: k.t,
      text: k.rank < 3 || !i || !sameDay(kept[i - 1].t, k.t) ? `${day(k.t)} ${hhmm(k.t)}` : hhmm(k.t),
    }));
  }

  /** high (also critical, and any word the task drawer shows as bad), medium or low (any other). */
  const severity = (e) => { const s = String(e.data?.severity || "").toLowerCase(); return /block|high|crit/.test(s) ? "high" : s === "medium" ? s : "low"; };
  const RANK = { high: 0, medium: 1, low: 2 };

  /** Groups of marks within `px` of the group's first: [{x, list}]. */
  function cluster(marks, ax, px) {
    const out = [];
    for (const m of marks) {
      const x = ax.x(m.t);
      const last = out[out.length - 1];
      if (last && x - last.x < px) last.list.push(m);
      else out.push({ x, list: [m] });
    }
    return out;
  }

  /** The stage bars and waiting bands of one lane in px. */
  function bars(segs, ax) {
    const out = [];
    let run = [];
    const flush = () => {
      if (!run.length) return;
      if (run.length === 1) out.push({ type: "bar", seg: run[0].seg, stage: run[0].seg.stage, x: run[0].x, w: SHORT_PX });
      else {
        const long = run.filter((r) => r.seg.stage !== "done").sort((a, b) => (b.seg.t1 - b.seg.t0) - (a.seg.t1 - a.seg.t0))[0];
        out.push({ type: "merged", segs: run.map((r) => r.seg), stage: long ? long.seg.stage : "done", x: run[0].x, w: MERGED_PX });
      }
      run = [];
    };
    for (const seg of segs) {
      const x = ax.x(seg.t0);
      const w = ax.x(seg.t1) - x;
      if (seg.stage === "needs-you") {
        flush();
        out.push({ type: "wait", seg, stage: seg.stage, x, w: Math.max(SHORT_PX, w) });
      } else if (w < SHORT_PX) run.push({ seg, x });
      else {
        flush();
        out.push({ type: "bar", seg, stage: seg.stage, x, w });
      }
    }
    flush();
    // Kept inside the plot: a minimum width at the right edge must not stick out of it.
    for (const b of out) b.x = Math.max(0, Math.min(b.x, ax.width - b.w));
    return out;
  }

  /** {ax, ticks, lanes: [{id, title, items}]}: every mark placed in `width` px, in time order. */
  function layout(model, width) {
    const ax = axis(model.from, model.to, model.times, width);
    const lanes = model.lanes.map((lane) => {
      const items = bars(lane.segs, ax).map((b) => ({ ...b, t: b.seg ? b.seg.t0 : b.segs[0].t0, key: `${b.type === "wait" ? "wait" : "stage"}:${(b.seg || b.segs[0]).key}` }));
      // Marks stay inside the plot, so the replay's shade covers them at either edge.
      const inside = (x, left, right) => Math.max(left, Math.min(x, ax.width - right));
      for (const c of cluster(lane.gates, ax, GATE_PX)) {
        items.push({ type: "gate", x: inside(c.x, 6, 6), w: GATE_PX, t: c.list[0].t, list: c.list, fail: c.list.some((m) => m.e.data?.result !== "pass"), key: `gate:${c.list[0].e.id}` });
      }
      for (const c of cluster(lane.finds, ax, FIND_PX)) {
        const worst = c.list.map((m) => severity(m.e)).sort((a, b) => RANK[a] - RANK[b])[0];
        const tail = 5 + (c.list.length > 1 ? 12 : 0) + (worst === "high" ? 4 : 0);
        items.push({ type: "finding", x: inside(c.x, 5, tail), w: FIND_PX, t: c.list[0].t, list: c.list, worst, key: `finding:${c.list[0].e.id}` });
      }
      items.sort((a, b) => a.t - b.t || a.x - b.x);
      return { id: lane.id, title: lane.title, items };
    });
    return { ax, ticks: ticks(ax), lanes };
  }

  /** `10:02–10:40 · 38m`; cut by the range or not over (at `cut`) it says so. */
  function span(seg, from, to, cut) {
    const open = seg.real1 == null || seg.real1 > cut;
    const end = open ? Math.min(cut, to) : seg.real1;
    const took = duration(end - seg.real0);
    const when = (t, ref) => (sameDay(t, ref) ? hhmm(t) : `${day(t)} ${hhmm(t)}`);
    if (seg.real0 < from) {
      const start = `since ${day(seg.real0)} ${hhmm(seg.real0)}`;
      return open ? `${start} · ${took} so far` : `${start} · until ${when(end, seg.real0)} · ${took}`;
    }
    const start = sameDay(seg.real0, to) ? hhmm(seg.real0) : `${day(seg.real0)} ${hhmm(seg.real0)}`;
    if (!open) return `${start}–${when(end, seg.real0)} · ${took}`;
    return cut < to ? `from ${start} · ${took} so far` : `${start}–now · ${took}`;
  }

  /**
   * A mark's tooltip as lines of text. `cut` is the replay's time: nothing later is told.
   * ctx: {lane, from, to, labels: stage names, reasons: needs-you names}.
   */
  function tip(item, ctx, cut = Infinity) {
    const { lane, from, to, labels = {}, reasons = {} } = ctx;
    const who = lane || "No task";
    const name = (s) => (s === "needs-you" ? "Waiting on you" : labels[s] || s);
    if (item.type === "bar" || item.type === "wait") {
      const seg = item.seg;
      if (seg.real0 > cut) return [who];
      const lines = [`${who} · ${name(seg.stage)} · ${span(seg, from, to, cut)}`];
      if (seg.reason) lines.push(seg.reason);
      for (const n of seg.needs || []) if (n.t <= cut) lines.push(`needs you: ${reasons[n.e.data?.reason] || n.e.data?.reason || ""}`);
      return lines;
    }
    if (item.type === "merged") {
      const segs = item.segs.filter((s) => s.t0 <= cut);
      if (!segs.length) return [who];
      return [`${who} · ${segs.length} short stages`, ...segs.map((s) => `${name(s.stage)} · ${hhmmss(s.real0)} · ${duration(Math.min(s.real1 ?? to, cut, to) - s.real0)}`)];
    }
    const list = item.list.filter((m) => m.t <= cut);
    const branches = lane ? [] : [...new Set(list.map((m) => m.e.branch).filter(Boolean))];
    const more = (rows) => (rows.length > 8 ? [...rows.slice(0, 8), `+${rows.length - 8} more`] : rows);
    if (item.type === "gate") {
      const row = (m, head) => {
        const d = m.e.data || {};
        return [`${head}${d.result === "pass" ? "passed" : "failed"}`, d.attempt != null && `attempt ${d.attempt} of ${d.max}`,
          d.seconds != null && Number.isFinite(Number(d.seconds)) && `${Math.round(d.seconds)}s`, m.e.branch, hhmmss(m.t)].filter(Boolean).join(" · ");
      };
      if (list.length === 1) return [row(list[0], "Gate ")];
      const failed = list.filter((m) => m.e.data?.result !== "pass").length;
      return [`${list.length} gate runs · ${failed} failed`, ...more(list.map((m) => row(m, "")))];
    }
    const count = { high: 0, medium: 0, low: 0 };
    for (const m of list) count[severity(m.e)]++;
    const head = `${list.length} finding${list.length === 1 ? "" : "s"} · ${Object.keys(count).filter((k) => count[k]).map((k) => `${count[k]} ${k}`).join(", ")}`;
    const rows = [...list].sort((a, b) => RANK[severity(a.e)] - RANK[severity(b.e)])
      .map((m) => `${m.e.data?.severity || "low"} · ${m.e.data?.file || "?"}: ${m.e.data?.summary || ""}`);
    return [branches.length ? `${head} · ${branches.join(", ")}` : head, ...more(rows)];
  }

  return { QUIET, BREAK_PX, DAY, timed, range, stages, build, axis, ticks, cluster, layout, tip, severity, duration, quiet, day, hhmm, hhmmss, dateValue, fromDateValue };
})();
if (typeof module !== "undefined") module.exports = TL;

// ---------- the view ----------

const TL_REDRAW_MS = 1000;    // live events redraw the lanes at most this often
const TL_SPEEDS = [60, 30, 10];
const TL_ITEM = "[data-tl]";  // every focusable mark and lane label

const tlHref = (name) => `${projectHref(name)}/timeline`;

function tlMount() {
  tlUnmount();
  const v = (S.tl = {
    name: S.name, byId: new Map(), loading: true, error: null, paged: null,
    range: "day", since: "", speed: 30, replay: null, newCount: 0,
    lay: null, model: null, width: 0, timer: null, last: 0, dirty: false,
    tip: { key: null, pinned: false, timer: null, el: null, dismissed: null },
  });
  const seg = (key, label) => h("button", { type: "button", class: "tl-range", "data-fk": `tl:range:${key}`, dataset: { range: key }, onclick: () => tlSetRange(key) }, label);
  v.date = h("input", { type: "date", "aria-label": "Since date", "data-fk": "tl:date", onchange: (e) => tlSetRange("since", e.target.value) });
  v.play = h("button", { class: "btn", type: "button", "data-fk": "tl:play", onclick: tlToggle }, "Play");
  v.stop = h("button", { class: "btn", type: "button", "data-fk": "tl:stop", onclick: tlStop }, "Stop");
  v.scrub = h("input", {
    type: "range", min: 0, max: 1000, step: 1, value: 1000, "aria-label": "Replay position", "data-fk": "tl:scrub",
    oninput: (e) => tlSeek(Number(e.target.value) / 1000),
    // Let go: rewrite the passed marks' texts, so none tells what now comes later.
    onchange: () => { if (v.replay && !v.replay.ended) tlPaint(true); },
    onkeydown: (e) => { if (e.key === " ") { e.preventDefault(); tlToggle(); } },
  });
  v.time = h("span", { class: "tl-time mono" });
  v.fresh = h("span", { class: "tl-new", role: "status" });
  v.controls = h("div", { class: "tl-controls" },
    h("div", { class: "tabs tl-ranges", role: "group", "aria-label": "Time range" }, seg("day", "Last 24 h"), seg("run", "Last run"), seg("since", "Since"), v.date),
    h("div", { class: "tl-replay" }, v.play, v.stop, v.scrub, v.time,
      h("select", { "aria-label": "Replay speed: the whole range in", "data-fk": "tl:speed", onchange: (e) => { v.speed = Number(e.target.value); } },
        TL_SPEEDS.map((s) => h("option", { value: s, selected: s === v.speed }, `${s} s`))),
      v.fresh));
  v.legend = h("div", { class: "tl-legend" });
  v.body = h("div", { class: "tl-body" });
  v.root = h("section", { id: "timeline", class: "tl", "aria-label": "Timeline" }, v.controls, v.legend, v.body);
  $("main").replaceChildren(v.root);
  v.root.addEventListener("pointerover", tlOver);
  v.root.addEventListener("pointerout", tlOut);
  v.root.addEventListener("focusin", tlFocus);
  v.root.addEventListener("focusout", tlBlur);
  v.root.addEventListener("click", tlClick);
  v.root.addEventListener("keydown", tlKey);
  v.root.addEventListener("pointerleave", () => { v.tip.dismissed = null; });
  // The lanes are placed in px, so a new width means a new layout.
  let wait = null;
  v.observer = new ResizeObserver(() => {
    clearTimeout(wait);
    wait = setTimeout(() => { if (S.tl === v && v.model && tlPlotWidth() !== v.width) keepFocus(tlDraw); }, 150);
  });
  v.observer.observe(v.body);
  v.cancelResize = () => clearTimeout(wait);
  tlRender();
  tlLoad(v);
}

/** Leaving the view: stop the animation, timers and observers. */
function tlUnmount() {
  const v = S.tl;
  if (!v) return;
  tlHalt(v);
  clearTimeout(v.timer);
  clearTimeout(v.tip.timer);
  v.tip.el?.remove();
  v.observer?.disconnect();
  v.cancelResize?.();
  S.tl = null;
}

/** Pages the events route from the start (or from the last page) to the end. */
async function tlLoad(v) {
  if (v.fetching) { v.again = true; return; }
  v.fetching = true;
  try {
    for (;;) {
      const after = v.paged == null ? "" : `&after=${v.paged}`;
      const evs = await getJSON(`/api/projects/${enc(v.name)}/events?limit=1000${after}`);
      if (S.tl !== v) return;
      tlTake(v, evs);
      // A page that brings no higher id ends it too, so a confused server can't loop us forever.
      const top = evs.reduce((max, e) => (e.id > max ? e.id : max), v.paged ?? -Infinity);
      const moved = top > (v.paged ?? -Infinity);
      if (moved) v.paged = top;
      if (evs.length < 1000 || !moved) break;
      if (v.loading) tlRender();
    }
    v.error = null;
  } catch (e) {
    if (S.tl !== v) return;
    // A failed catch-up keeps what's on screen; only a failed first load is an error.
    if (v.loading) v.error = e.status === 404 && /^404/.test(e.message) ? "This hived has no events route (404). Update hived." : errText(e);
  } finally {
    v.fetching = false;
  }
  const first = v.loading;
  v.loading = false;
  if (first) keepFocus(tlRender);
  else tlSchedule();
  if (v.again) { v.again = false; tlLoad(v); }
}

/** Adds events by id (none doubled between paging and the stream); returns how many were new. */
function tlTake(v, evs) {
  let added = 0;
  for (const e of evs) {
    if (e.id == null || v.byId.has(e.id)) continue;
    v.byId.set(e.id, e);
    added++;
  }
  return added;
}

/** New events from the live stream: stored, drawn unless a replay has the axis frozen. */
function tlStream(evs) {
  const v = S.tl;
  if (!v) return;
  const added = tlTake(v, evs);
  if (!added || v.loading) return;
  if (v.replay && !v.replay.ended) {
    v.newCount += added;
    tlControls();
  } else tlSchedule();
}

/** The stream opened again: fetch whatever it may have skipped. */
function tlCatchUp() {
  const v = S.tl;
  if (v && !v.error) tlLoad(v); // while it's still loading, this asks for one more round
}

/** Redraws soon, at most once a second, and only when the person's hands are off. */
function tlSchedule() {
  const v = S.tl;
  if (!v || v.timer) return;
  v.timer = setTimeout(() => {
    v.timer = null;
    if (S.tl === v) whenIdle(tlLive);
  }, Math.max(0, TL_REDRAW_MS - (Date.now() - v.last)));
}

/** A background redraw: held back while a replay runs. */
function tlLive() {
  const v = S.tl;
  if (v && !(v.replay && !v.replay.ended)) tlRender();
}

const tlRangeValue = (v) => ({ kind: v.range, since: TL.fromDateValue(v.since) });

function tlSetRange(kind, date) {
  const v = S.tl;
  if (kind === "since") {
    const d = date ?? v.since;
    v.since = Number.isNaN(TL.fromDateValue(d)) ? TL.dateValue(Date.now()) : d;
  }
  v.range = kind;
  tlHalt(v);
  v.replay = null;
  v.newCount = 0;
  tlHideTip();
  tlRender();
}

/** The whole view from the stored events: a new model and layout. */
function tlRender() {
  const v = S.tl;
  if (!v) return;
  v.last = Date.now();
  v.newCount = 0;
  v.model = v.loading || v.error || !v.byId.size ? null
    : TL.build({ events: [...v.byId.values()], tasks: S.state?.tasks, range: tlRangeValue(v), now: Date.now() });
  tlDraw();
}

const tlPlotWidth = () => {
  const el = S.tl?.body.querySelector(".tl-axis .tl-plot");
  return el ? Math.floor(el.clientWidth) : 0;
};

function tlDraw() {
  const v = S.tl;
  if (!v) return;
  v.drawing = true; // rebuilding removes the focused mark: that blur isn't the person's
  try { tlBuild(v); } finally { v.drawing = false; }
}

function tlBuild(v) {
  v.lay = null;
  v.items = [];
  v.width = 0;
  // Keeps the page's scroll position while the chart is rebuilt and measured.
  v.body.style.minHeight = `${v.body.offsetHeight}px`;
  const msg = (cls, ...kids) => { put(v.body, h("div", { class: cls }, ...kids)); v.body.style.minHeight = ""; put(v.legend); tlControls(); tlSyncTip(); };
  if (v.error) {
    return msg("banner tl-msg", `Couldn't load the timeline: ${v.error} `,
      h("button", { class: "btn", type: "button", "data-fk": "tl:retry", onclick: () => { v.error = null; v.loading = true; tlRender(); tlLoad(v); } }, "Retry"));
  }
  if (v.loading) return msg("muted pad", v.byId.size ? `Loading timeline… ${v.byId.size.toLocaleString("en-GB")} events` : "Loading timeline…");
  if (!v.byId.size) return msg("empty-state", "No events yet. Lanes appear when a task is claimed or moved.");
  const m = v.model;
  if (!m.inRange) {
    return msg("empty-state", h("p", null, "Nothing happened in this range"),
      h("button", { class: "btn", type: "button", "data-fk": "tl:first", onclick: () => tlSetRange("since", TL.dateValue(m.firstT)) }, `Show since ${TL.day(m.firstT)}`));
  }
  const axisPlot = h("div", { class: "tl-plot" });
  const lanes = h("div", { class: "tl-lanes" });
  const chart = h("div", { class: "tl-chart" },
    h("div", { class: "tl-axis" }, h("div", { class: "tl-name" }), axisPlot),
    lanes);
  const top = document.querySelector(".top");
  chart.style.setProperty("--tl-top", `${top ? top.offsetHeight : 0}px`);
  put(v.body, chart);
  v.width = tlPlotWidth();
  const lay = (v.lay = TL.layout(m, Math.max(100, v.width)));
  const breaks = lay.ax.pieces.filter((p) => p.quiet);
  put(axisPlot,
    breaks.map((p) => h("div", { class: "tl-break-label", style: `left:${p.x0}px;width:${p.x1 - p.x0}px`, title: `${TL.duration(p.t1 - p.t0)} quiet` },
      p.x1 - p.x0 >= 12 ? `${TL.quiet(p.t1 - p.t0)} quiet` : "")),
    lay.ticks.map((t) => h("span", { class: "tl-tick", style: `left:${t.x}px` }, t.text)));
  lanes.append(h("div", { class: "tl-breaks", "aria-hidden": "true" }, breaks.map((p) => h("div", { class: "tl-break", style: `left:${p.x0}px;width:${p.x1 - p.x0}px` }))));
  lay.lanes.forEach((lane, li) => {
    const stop = (el) => { el.tabIndex = 0; };
    const name = lane.id
      ? h("button", { class: "tl-name", type: "button", title: `${lane.id}  ${lane.title}`, tabindex: -1, "data-tl": "name", "data-lane": li, "data-fk": `tl:name:${lane.id}` },
        h("b", null, lane.id), "  ", lane.title)
      : h("div", { class: "tl-name", title: "Gate runs and findings with no task" }, "No task");
    if (lane.id) stop(name);
    const plot = h("div", { class: "tl-plot" });
    lane.items.forEach((item) => {
      const el = tlItem(lane, item);
      el.dataset.tl = v.items.length;
      el.dataset.lane = li;
      v.items.push({ el, item, lane });
      plot.append(el);
    });
    // The lane's one Tab stop: its label, or its first mark when it has no task.
    if (!lane.id && plot.firstChild) stop(plot.firstChild);
    lanes.append(h("div", { class: `tl-lane${lane.id ? "" : " loose"}` }, name, plot));
  });
  for (const it of v.items) it.el.setAttribute("aria-label", tlText(it).join(". "));
  v.head = h("div", { class: "tl-head", hidden: true });
  v.shade = h("div", { class: "tl-shade", hidden: true });
  lanes.append(h("div", { class: "tl-over", "aria-hidden": "true" }, v.shade, v.head));
  v.body.style.minHeight = "";
  tlLegend();
  if (v.replay && !v.replay.ended) tlPaint(true);
  tlControls();
  tlSyncTip();
}

/** One mark as an element placed in px. */
function tlItem(lane, item) {
  const attrs = { tabindex: -1, role: "button", "data-fk": `tl:${lane.id || "-"}:${item.key}` };
  if (item.type === "gate") {
    return h("div", { ...attrs, class: `tl-item tl-gate ${item.fail ? "fail" : "pass"}`, style: `left:${item.x - 6}px` },
      h("i", null, item.list.length > 1 ? "" : item.fail ? "×" : ""), item.list.length > 1 ? h("b", null, String(item.list.length)) : null);
  }
  if (item.type === "finding") {
    return h("div", { ...attrs, class: `tl-item tl-finding ${item.worst}`, style: `left:${item.x - 5}px` },
      h("i"), item.list.length > 1 ? h("b", null, String(item.list.length)) : null, item.worst === "high" ? h("em", null, "!") : null);
  }
  const style = `left:${item.x}px;width:${item.w}px`;
  if (item.type === "wait") return h("div", { ...attrs, class: "tl-item tl-wait", style }, item.w >= 90 ? h("span", null, "waiting on you") : null);
  return h("div", {
    ...attrs, style, dataset: { stage: item.stage },
    class: `tl-item tl-bar${item.stage === "done" && item.type === "bar" ? " done" : ""}${item.type === "bar" && item.w >= 60 && item.stage !== "done" ? " named" : ""}${item.w <= 6 ? " short" : ""}`,
  }, item.type === "bar" && item.w >= 60 && item.stage !== "done" ? h("span", null, STAGE_LABEL[item.stage] || item.stage) : null);
}

function tlText(it, cut) {
  const m = S.tl.model;
  return TL.tip(it.item, { lane: it.lane.id, from: m.from, to: m.to, labels: STAGE_LABEL, reasons: REASON_LABEL }, cut);
}

function tlLegend() {
  const v = S.tl;
  const present = new Set(v.model.lanes.flatMap((l) => l.segs.map((s) => s.stage)));
  const key = (cls, text, stage) => h("span", stage ? { dataset: { stage } } : null, h("i", { class: cls }), text);
  put(v.legend,
    STAGES.filter((s) => s !== "needs-you" && present.has(s)).map((s) => key(s === "done" ? "k-line" : "k-bar", STAGE_LABEL[s], s)),
    key("k-wait", "Waiting on you"), key("k-pass", "Gate passed"), key("k-fail", "Gate failed"), key("k-find", "Review finding"),
    key("k-quiet", "Quiet time collapsed"));
}

function tlControls() {
  const v = S.tl;
  for (const b of v.controls.querySelectorAll(".tl-range")) {
    const on = b.dataset.range === v.range;
    b.classList.toggle("on", on);
    b.setAttribute("aria-pressed", String(on));
  }
  const d = v.since || TL.dateValue(Date.now());
  if (document.activeElement !== v.date && v.date.value !== d) v.date.value = d;
  const r = v.replay;
  const can = !!v.lay;
  v.play.disabled = v.scrub.disabled = !can;
  v.play.textContent = r?.playing ? "Pause" : r?.ended ? "Replay" : "Play";
  v.stop.disabled = !r;
  v.scrub.value = String(Math.round((r ? r.pos : 1) * 1000));
  v.time.textContent = can ? tlStamp(r && !r.ended ? v.lay.ax.t(r.pos * v.lay.ax.width) : v.model.to) : "";
  v.fresh.textContent = v.newCount ? plural(v.newCount, "new event") : "";
}
const tlStamp = (t) => `${TL.day(t)} ${TL.hhmmss(t)}`;

// ---------- replay ----------

const tlReduced = () => window.matchMedia("(prefers-reduced-motion: reduce)").matches;

/** Stops the animation, keeping where the replay is. */
function tlHalt(v) {
  cancelAnimationFrame(v.replay?.raf);
  clearInterval(v.replay?.tick);
  if (v.replay) v.replay.playing = false;
}

/** A replay over the lanes as drawn: the axis stays put until it stops. */
function tlBegin() {
  const v = S.tl;
  if (v.replay && !v.replay.ended) return v.replay;
  keepFocus(tlRender);
  if (!v.lay) return null;
  v.replay = { playing: false, ended: false, pos: 0 };
  tlHideTip();
  tlPaint(true);
  return v.replay;
}

function tlToggle() {
  const v = S.tl;
  if (!v?.lay) return;
  if (v.replay?.playing) return tlPause();
  const r = tlBegin();
  if (!r) return;
  r.playing = true;
  const run = (ms) => {
    r.pos = Math.min(1, r.pos + ms / (v.speed * 1000));
    if (r.pos >= 1) return tlEnd();
    tlPaint();
  };
  if (tlReduced()) r.tick = setInterval(() => run(500), 500);
  else {
    let prev = null;
    const frame = (now) => {
      // A throttled tab still replays in the chosen time; a long sleep doesn't skip to the end.
      const ms = prev == null ? 0 : Math.min(1000, now - prev);
      prev = now;
      run(ms);
      if (r.playing && v.replay === r) r.raf = requestAnimationFrame(frame);
    };
    r.raf = requestAnimationFrame(frame);
  }
  tlControls();
}

function tlPause() {
  const v = S.tl;
  if (!v?.replay?.playing) return;
  tlHalt(v);
  tlPaint(true);
  tlControls();
}

function tlSeek(pos) {
  const r = tlBegin();
  if (!r) return;
  r.pos = Math.min(1, Math.max(0, pos));
  if (!r.playing && r.pos >= 1) return tlEnd();
  tlPaint();
  tlControls(); // Stop and the button's word, also when the scrubber started the replay
}

/** The full view again; events stored during the replay are drawn. */
function tlEnd() {
  const v = S.tl;
  tlHalt(v);
  v.replay.ended = true;
  v.replay.pos = 1;
  tlHideTip();
  keepFocus(tlRender);
}

function tlStop() {
  const v = S.tl;
  if (!v?.replay) return;
  tlHalt(v);
  v.replay = null;
  tlHideTip();
  keepFocus(tlRender);
}

/**
 * Moves the playhead, shade, time and scrubber; marks passed become reachable. `labels` (not
 * per frame) also rewrites every passed mark's text so none tells what comes later.
 */
function tlPaint(labels) {
  const v = S.tl;
  const r = v.replay;
  if (!v.lay || !r) return;
  const w = v.lay.ax.width;
  const x = r.pos * w;
  const t = v.lay.ax.t(x);
  if (!r.order || r.lay !== v.lay) {
    r.lay = v.lay;
    r.order = [...v.items].sort((a, b) => a.item.x - b.item.x);
    for (const it of r.order) it.el.inert = true;
    r.next = 0;
    labels = true;
  }
  while (r.next < r.order.length && r.order[r.next].item.x <= x) {
    const it = r.order[r.next++];
    it.el.inert = false;
    if (!labels) it.el.setAttribute("aria-label", tlText(it, t).join(". "));
  }
  while (r.next > 0 && r.order[r.next - 1].item.x > x) r.order[--r.next].el.inert = true;
  if (labels) for (let i = 0; i < r.next; i++) r.order[i].el.setAttribute("aria-label", tlText(r.order[i], t).join(". "));
  v.head.hidden = v.shade.hidden = false;
  v.head.style.transform = `translateX(${x}px)`;
  v.shade.style.transform = `scaleX(${1 - r.pos})`;
  v.scrub.value = String(Math.round(r.pos * 1000));
  v.time.textContent = tlStamp(t);
}

/** The replay's time, or none: tooltips tell nothing after it. */
function tlCut() {
  const v = S.tl;
  return v.replay && !v.replay.ended && v.lay ? v.lay.ax.t(v.replay.pos * v.lay.ax.width) : Infinity;
}

// ---------- tooltip and keyboard ----------

const tlOf = (el) => {
  const n = el?.closest?.(TL_ITEM)?.dataset.tl;
  return n == null || n === "name" ? null : S.tl.items[Number(n)];
};

function tlShow(it, pinned) {
  const v = S.tl;
  const tipState = v.tip;
  clearTimeout(tipState.timer);
  if (!tipState.el) {
    tipState.el = h("div", { class: "tl-tip", role: "tooltip" });
    tipState.el.addEventListener("pointerenter", () => clearTimeout(tipState.timer));
    tipState.el.addEventListener("pointerleave", tlLater);
    document.body.append(tipState.el);
  }
  const el = tipState.el;
  tipState.key = it.el.dataset.fk;
  tipState.pinned = pinned;
  const [first, ...rest] = tlText(it, tlCut());
  // Event text is untrusted: h() adds it as text nodes.
  put(el, h("div", { class: "tl-tip-head" }, first), rest.map((line) => h("div", null, line)),
    pinned && it.lane.id ? h("button", { class: "btn", type: "button", "data-fk": "tl:open", onclick: () => { const id = it.lane.id; tlHideTip(); openTask(id); } }, `Open ${it.lane.id}`) : null);
  el.hidden = false;
  el.classList.toggle("pinned", pinned);
  const a = it.el.getBoundingClientRect();
  const b = el.getBoundingClientRect();
  const left = Math.max(8, Math.min(a.left, document.documentElement.clientWidth - b.width - 8));
  let top = a.bottom + 6;
  if (top + b.height > window.innerHeight - 8) top = Math.max(8, a.top - b.height - 6);
  el.style.left = `${left}px`;
  el.style.top = `${top}px`;
}

function tlHideTip() {
  const t = S.tl?.tip;
  if (!t) return;
  clearTimeout(t.timer);
  t.key = null;
  t.pinned = false;
  if (t.el) t.el.hidden = true;
}

/** After a redraw, an open tooltip follows its mark, so a live event doesn't close it mid-read. */
function tlSyncTip() {
  const t = S.tl.tip;
  if (!t.key) return;
  const it = (S.tl.items || []).find((x) => x.el.dataset.fk === t.key);
  if (it && !it.el.inert) tlShow(it, t.pinned);
  else tlHideTip();
}

function tlLater() {
  const t = S.tl?.tip;
  if (!t || t.pinned) return;
  clearTimeout(t.timer);
  t.timer = setTimeout(tlHideTip, 200);
}

function tlOver(e) {
  const it = tlOf(e.target);
  const t = S.tl.tip;
  // Closed with Escape under a resting pointer: a redraw's new element must not bring it back.
  if (t.dismissed && it?.el.dataset.fk === t.dismissed) return;
  t.dismissed = null;
  if (!it || t.pinned || it.el.contains(e.relatedTarget)) return;
  clearTimeout(t.timer);
  t.timer = setTimeout(() => tlShow(it, false), 100);
}

function tlOut(e) {
  const it = tlOf(e.target);
  if (it && !it.el.contains(e.relatedTarget)) tlLater();
}

function tlFocus(e) {
  const el = e.target.closest(TL_ITEM);
  if (!el) return;
  // Roving tabindex: the lane's Tab stop is wherever its focus last was.
  for (const other of el.closest(".tl-lane").querySelectorAll(TL_ITEM)) other.tabIndex = other === el ? 0 : -1;
  // A focus that a redraw put back (dashboard.js's keepFocus) opens and closes nothing.
  if (typeof restoringFocus !== "undefined" && restoringFocus) return;
  const it = tlOf(el);
  const t = S.tl.tip;
  if (it && !(t.pinned && t.key === el.dataset.fk)) tlShow(it, false);
  else if (!it && !t.pinned) tlHideTip();
}

function tlBlur(e) {
  const v = S.tl;
  if (v && !v.drawing && !v.tip.pinned && v.tip.key === e.target.dataset.fk) tlHideTip();
}

function tlClick(e) {
  const el = e.target.closest(TL_ITEM);
  if (!el) return;
  if (el.dataset.tl === "name") return openTask(el.querySelector("b").textContent);
  tlShow(tlOf(el), true);
}

function tlKey(e) {
  const el = e.target.closest(TL_ITEM);
  if (!el) return;
  if ((e.key === "Enter" || e.key === " ") && el.dataset.tl !== "name") {
    e.preventDefault();
    tlShow(tlOf(el), true);
    S.tl.tip.el.querySelector("button")?.focus();
    return;
  }
  const side = { ArrowLeft: -1, ArrowRight: 1 }[e.key];
  const vert = { ArrowUp: -1, ArrowDown: 1 }[e.key];
  if (!side && !vert) return;
  e.preventDefault();
  const lanes = [...S.tl.body.querySelectorAll(".tl-lane")];
  const reach = (lane) => [...lane.querySelectorAll(TL_ITEM)].filter((x) => !x.inert);
  const li = Number(el.dataset.lane);
  let next = null;
  if (side) {
    const all = reach(lanes[li]);
    next = all[all.indexOf(el) + side];
  } else if (lanes[li + vert]) {
    const all = reach(lanes[li + vert]);
    if (el.dataset.tl === "name") next = all.find((x) => x.dataset.tl === "name") || all[0];
    else {
      const x = el.getBoundingClientRect().left;
      const marks = all.filter((c) => c.dataset.tl !== "name");
      next = marks.sort((a, b) => Math.abs(a.getBoundingClientRect().left - x) - Math.abs(b.getBoundingClientRect().left - x))[0] || all[0];
    }
  }
  next?.focus();
}

// Escape closes the tooltip and nothing else (the drawer stays); so does a click outside it.
// (Skipped under node, which only reads TL.)
if (typeof window !== "undefined") window.addEventListener("keydown", (e) => {
  const t = typeof S === "undefined" ? null : S.tl?.tip;
  if (e.key !== "Escape" || !t?.key) return;
  e.stopPropagation();
  e.preventDefault();
  const inTip = t.el.contains(document.activeElement);
  const key = t.key;
  if (inTip) S.tl.body.querySelector(`[data-fk="${CSS.escape(key)}"]`)?.focus();
  tlHideTip();
  t.dismissed = key;
}, true);
if (typeof window !== "undefined") window.addEventListener("pointerdown", (e) => {
  const t = typeof S === "undefined" ? null : S.tl?.tip;
  if (t?.key && !t.el.contains(e.target) && !e.target.closest?.(TL_ITEM)) tlHideTip();
}, true);
