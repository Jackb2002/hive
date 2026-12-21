// hive dashboard demo (?demo in the URL): fakes the v2 write routes, the events route,
// settings and presets in the browser, so the dashboard can be tried against the
// `demo_server` test (hived/tests/http_routes.rs) before hived has them. Actions post
// ordinary events to POST /events so the live stream moves the page as hived would.
// Not loaded without ?demo. window.hiveDemo.touchSettings() makes the next save hit 409.
"use strict";

(() => {
  const realFetch = window.fetch.bind(window);
  const TOKEN = "demo-token";
  const meta = document.querySelector('meta[name="hive-token"]');
  if (meta) meta.content = TOKEN;

  const ROLES = ["architect", "developer", "developer", "tester", "designer", "developer", "reviewer", "writer", "analyst"];
  const O = {
    approved: new Set(),
    released: new Set(),
    answered: new Set(),
    requested: new Map(), // task -> ts; start.requested, not yet claimed (T13)
    started: new Set(), // claimed after a start request: shown claimed and building
    ticks: {}, // task -> {index: done}
    stage: {}, // task -> stage we know it's in, for checks
    older: {}, // task -> synthetic older events (the "full" timeline)
    settings: {
      etag: "1",
      toml: `# hive config for kiln. Format: docs/config.md.
[project]
name = "kiln"
spec = "PLAN.md"
serial_files = "Cargo.toml, Cargo.lock"

[checks]
on_edit = "cargo fmt --all"
on_stop = "cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace"
max_stop_retries = 3

[roles]
enabled = "architect, designer, developer, tester, reviewer"
designer = "senior"

[workflow]
needs_you = "every-merge"
approve_plans = "yes"
design_review = "ui-tasks"

[organiser]
max_children = 3
archive_after_merge = "yes"
`,
    },
  };

  const PRESETS = [
    ["prototype", "Quick prototype", "Trying an idea fast: Developer and Tester only; you're involved for failures only; up to 4 in parallel.",
      { "roles.enabled": "developer, tester", "workflow.needs_you": "failures", "workflow.approve_plans": "no", "organiser.max_children": 4, "organiser.archive_after_merge": "yes" }],
    ["careful", "Careful", "Shared or long-lived code: every role except Designer; you approve plans and every merge; 2 in parallel.",
      { "roles.enabled": "product, architect, developer, tester, reviewer, analyst, writer", "workflow.needs_you": "every-merge", "workflow.approve_plans": "yes", "organiser.max_children": 2, "organiser.archive_after_merge": "yes" }],
    ["ui-heavy", "UI-heavy", "Apps like kiln: Designer on, design review on UI tasks, manual checks on; 3 in parallel.",
      { "roles.enabled": "product, architect, designer, developer, tester, reviewer, analyst", "roles.designer": "senior", "workflow.needs_you": "manual-checks", "workflow.approve_plans": "yes", "workflow.design_review": "ui-tasks", "organiser.max_children": 3, "organiser.archive_after_merge": "yes" }],
  ].map(([name, title, summary, v]) => {
    const base = { "project.name": "my-project", "project.spec": "PLAN.md", "project.serial_files": "", "checks.on_edit": "", "checks.on_stop": "", "checks.max_stop_retries": 3, ...v };
    return { name, title, summary, toml: `# hive preset: ${title}. Settings: docs/settings.md\n` + Object.entries(base).reduce((t, [k, val]) => setKey(t, k, val), "") };
  });

  // ---------- tiny hive.toml reader and writer (one key = value per line) ----------

  function values(toml) {
    const out = {};
    let sec = "";
    for (const line of toml.split("\n")) {
      const s = line.match(/^\s*\[([^\]]+)\]/);
      if (s) { sec = s[1].trim(); continue; }
      const kv = line.match(/^\s*([A-Za-z0-9_-]+)\s*=\s*("([^"]*)"|[^#\s]+)/);
      if (kv) out[`${sec}.${kv[1]}`] = kv[3] != null ? kv[3] : Number.isNaN(Number(kv[2])) ? kv[2] : Number(kv[2]);
    }
    return out;
  }
  function setKey(toml, key, val) {
    const [sec, k] = [key.slice(0, key.lastIndexOf(".")), key.slice(key.lastIndexOf(".") + 1)];
    const text = typeof val === "number" ? String(val) : `"${String(val).replace(/"/g, '\\"')}"`;
    const lines = toml ? toml.replace(/\n$/, "").split("\n") : [];
    let cur = "", secEnd = -1, found = false;
    for (let i = 0; i < lines.length; i++) {
      const s = lines[i].match(/^\s*\[([^\]]+)\]/);
      if (s) { cur = s[1].trim(); continue; }
      if (cur !== sec) continue;
      if (lines[i].trim()) secEnd = i;
      const kv = lines[i].match(/^(\s*)([A-Za-z0-9_-]+)(\s*=\s*)("[^"]*"|[^#\s]+)(.*)$/);
      if (kv && kv[2] === k) { lines[i] = `${kv[1]}${k}${kv[3]}${text}${kv[5]}`; found = true; }
    }
    if (!found) {
      if (secEnd >= 0) lines.splice(secEnd + 1, 0, `${k} = ${text}`);
      else {
        if (!lines.some((l) => new RegExp(`^\\s*\\[${sec}\\]`).test(l))) lines.push(...(lines.length ? [""] : []), `[${sec}]`);
        lines.push(`${k} = ${text}`);
      }
    }
    return lines.join("\n") + "\n";
  }

  // ---------- helpers ----------

  const json = (status, body) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
  const fail = (status, error) => json(status, { error });
  const now = () => new Date().toISOString().replace(/\.\d+Z$/, "Z");
  const later = (ms) => new Promise((r) => setTimeout(r, ms));
  async function state(p) {
    const r = await realFetch(`/api/projects/${encodeURIComponent(p)}`);
    return r.ok ? overlay(await r.json()) : null;
  }
  function post(project, kind, task, data) {
    return realFetch("/events", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ ts: now(), project, kind, task, agent: "you", data }),
    });
  }

  /** Adds what the fake routes changed to a real ProjectState. */
  function overlay(st) {
    st.tasks.forEach((t, i) => {
      if (i % 5 !== 4) t.role = ROLES[i % ROLES.length];
      for (const [k, v] of Object.entries(O.ticks[t.id] || {})) if (t.done_when[k]) t.done_when[k].done = v;
      if (O.released.has(t.id) && t.stage === "planned") t.claim = null;
      t.approved = O.approved.has(t.id) && t.stage === "needs-you";
      t.start_requested = O.requested.get(t.id) && t.stage === "planned" ? O.requested.get(t.id) : null;
      if (O.started.has(t.id) && t.stage === "building" && !t.claim) t.claim = { agent: "developer", level: "senior", branch: `wt/${t.id.toLowerCase()}`, session: null, since: now() };
      O.stage[t.id] = t.stage;
    });
    st.agents = st.agents.filter((a) => !(O.released.has(a.task) && O.stage[a.task] === "planned"));
    st.open_questions = st.open_questions.filter((q) => !O.answered.has(q.id));
    st.needs_you = st.needs_you.filter((n) => !(n.question && O.answered.has(n.question)));
    for (const q of st.open_questions) {
      if (!st.needs_you.some((n) => n.question === q.id)) {
        st.needs_you.push({ reason: "answer", task: q.task, question: q.id, detail: q.text, since: q.raised_at });
      }
    }
    for (const t of st.tasks) {
      const open = t.done_when.filter((c) => c.manual && !c.done).length;
      if (open && ["verifying", "review", "needs-you"].includes(t.stage) && !st.needs_you.some((n) => n.task === t.id && n.reason === "manual-check")) {
        st.needs_you.push({ reason: "manual-check", task: t.id, question: null, detail: `${open} manual check${open === 1 ? "" : "s"} to tick`, since: t.stage_since });
      }
    }
    st.needs_you.sort((a, b) => Date.parse(a.since) - Date.parse(b.since));
    return st;
  }

  function olderEvents(p, t) {
    if (!O.older[t.id]) {
      const base = Date.parse(t.stage_since) - 6 * 3600e3;
      const at = (h) => new Date(base + h * 3600e3).toISOString().replace(/\.\d+Z$/, "Z");
      O.older[t.id] = [
        { id: -900, ts: at(0), project: p, kind: "task.stage", task: t.id, agent: "planner", level: "lead", data: { from: "backlog", to: "spec" } },
        { id: -899, ts: at(0.5), project: p, kind: "task.stage", task: t.id, agent: "planner", level: "lead", data: { from: "spec", to: "planned" } },
        { id: -898, ts: at(1), project: p, kind: "question.open", task: t.id, agent: "planner", level: "lead", data: { id: "Q0", text: "Keep the old file format?" } },
        { id: -897, ts: at(1.2), project: p, kind: "question.answered", task: t.id, agent: "you", data: { id: "Q0", text: "No, migrate it." } },
      ];
    }
    return O.older[t.id];
  }

  const CAN = {
    backlog: ["spec"], spec: ["planned"], planned: ["building"], building: ["planned", "verifying"],
    verifying: ["building", "review", "needs-you"], review: ["building", "needs-you", "done"], "needs-you": ["building", "review", "done"],
  };

  // ---------- the fake routes ----------

  async function route(method, path, query, body) {
    if (method === "GET" && path === "/api/presets") return json(200, PRESETS);
    let m = path.match(/^\/api\/projects\/([^/]+)(\/.*)?$/);
    if (!m) return null;
    const p = decodeURIComponent(m[1]);
    const rest = m[2] || "";
    if (method === "GET" && rest === "") {
      const st = await state(p);
      return st ? json(200, st) : fail(404, `no project ${p}`);
    }
    if (method === "GET" && rest === "/events") {
      const st = await state(p);
      if (!st) return fail(404, `no project ${p}`);
      const task = query.get("task");
      const kind = query.get("kind");
      const after = Number(query.get("after") || -Infinity);
      const limit = Math.min(Number(query.get("limit") || 200), 1000);
      let evs = st.events;
      if (task) {
        const t = st.tasks.find((x) => x.id === task);
        if (!t) return fail(404, `no task ${task}`);
        evs = [...olderEvents(p, t), ...evs];
      }
      evs = evs.filter((e) => (!task || e.task === task) && (!kind || e.kind === kind) && e.id > after);
      return json(200, evs.slice(0, limit));
    }
    if (method === "GET" && rest === "/settings") {
      return json(200, { toml: O.settings.toml, values: values(O.settings.toml), etag: O.settings.etag });
    }
    if (method === "GET") return null;

    // Writes need the token.
    if (body.__token !== TOKEN) return fail(401, "missing or wrong X-Hive-Token");
    await later(350);
    if (method === "PUT" && rest === "/settings") {
      if (body.etag !== O.settings.etag) return fail(409, "hive.toml changed since it was read");
      if (!body.values || typeof body.values !== "object") return fail(400, "values must be an object");
      for (const [k, v] of Object.entries(body.values)) {
        if (!/^[a-z_]+\.[a-z_]+$/.test(k)) return fail(400, `bad key ${k}`);
        O.settings.toml = setKey(O.settings.toml, k, v);
      }
      O.settings.etag = String(Number(O.settings.etag) + 1);
      return json(200, { toml: O.settings.toml, values: values(O.settings.toml), etag: O.settings.etag });
    }
    const st = await state(p);
    if (!st) return fail(404, `no project ${p}`);

    m = rest.match(/^\/questions\/([^/]+)\/answer$/);
    if (method === "POST" && m) {
      const id = decodeURIComponent(m[1]);
      if (O.answered.has(id)) return fail(409, `${id} is already answered`);
      const q = st.open_questions.find((x) => x.id === id);
      if (!q) return fail(404, `no question ${id}`);
      if (!String(body.text || "").trim()) return fail(400, "text is empty");
      O.answered.add(id);
      await post(p, "question.answered", q.task || undefined, { id, text: body.text });
      return json(200, { ...q, status: "answered", answer: body.text, answered_at: now() });
    }

    m = rest.match(/^\/tasks\/([^/]+)\/(move|tick|release|approve)$/);
    if (method !== "POST" || !m) return fail(404, `no route ${method} ${path}`);
    const id = decodeURIComponent(m[1]);
    const t = st.tasks.find((x) => x.id === id);
    if (!t) return fail(404, `no task ${id} in this project`);
    switch (m[2]) {
      case "move": {
        if (body.to === "done") return fail(409, "Merges go through the organiser");
        if (t.stage === "planned" && body.to === "building") {
          if (O.requested.has(id)) return fail(409, `Already asked to start ${id}.`);
          const waiting = t.depends.filter((d) => st.tasks.find((x) => x.id === d)?.stage !== "done");
          if (waiting.length) return fail(409, `${id} can't start: waiting for ${waiting.join(", ")}.`);
          if (!t.ready) return fail(409, `${id} can't start: it changes files of a running task (${(t.files || []).join(", ") || "its files"}).`);
          O.requested.set(id, now());
          await post(p, "start.requested", id, {});
          // The organiser's child claims it a few seconds later.
          setTimeout(async () => {
            O.requested.delete(id);
            O.started.add(id);
            await post(p, "task.claim", id, {});
            await post(p, "task.stage", id, { from: "planned", to: "building" });
          }, 4000);
          return json(200, { requested: true, task: t });
        }
        if (!(CAN[t.stage] || []).includes(body.to) && body.to !== "blocked") return fail(400, `can't move ${id} from ${t.stage} to ${body.to}`);
        await post(p, "task.stage", id, { from: t.stage, to: body.to, reason: body.reason || undefined });
        O.approved.delete(id);
        return json(200, { ...t, stage: body.to });
      }
      case "tick": {
        const i = Number(body.item) - 1;
        if (!t.done_when[i]) return fail(400, `${id} has no done-when item ${body.item}`);
        const done = body.done !== false;
        (O.ticks[id] = O.ticks[id] || {})[i] = done;
        await post(p, "task.tick", id, { item: i + 1, text: t.done_when[i].text, done });
        return json(200, t);
      }
      case "release": {
        if (!t.claim || t.stage !== "building") return fail(400, `${id} is not claimed`);
        O.released.add(id);
        await post(p, "task.release", id, {});
        await post(p, "task.stage", id, { from: "building", to: "planned" });
        return json(200, { ...t, stage: "planned", claim: null });
      }
      case "approve": {
        if (t.stage !== "needs-you") return fail(400, `${id} is in ${t.stage}, not needs-you`);
        if (O.approved.has(id)) return fail(409, `${id} is already approved`);
        O.approved.add(id);
        // The demo server doesn't know merge.approved yet; any event moves the page.
        await post(p, "tool.use", id, { tool: `merge approved${body.note ? `: ${body.note}` : ""} (demo)` });
        return json(200, { ...t, approved: true });
      }
    }
    return null;
  }

  window.fetch = async (input, init = {}) => {
    const url = new URL(typeof input === "string" ? input : input.url, location.href);
    const method = (init.method || "GET").toUpperCase();
    if (url.origin === location.origin && url.pathname.startsWith("/api/")) {
      let body = {};
      if (init.body) { try { body = JSON.parse(init.body); } catch (_) { return fail(400, "body is not JSON"); } }
      const headers = new Headers(init.headers || {});
      body.__token = headers.get("x-hive-token");
      const res = await route(method, url.pathname, url.searchParams, body);
      if (res) return res;
    }
    return realFetch(input, init);
  };

  window.hiveDemo = {
    /** Changes hive.toml behind the page's back, so the next save gets 409. */
    touchSettings() {
      O.settings.toml = setKey(O.settings.toml, "checks.max_stop_retries", 4);
      O.settings.etag = String(Number(O.settings.etag) + 1);
    },
  };
  console.info("hive demo: v2 routes are faked in this page");
})();
