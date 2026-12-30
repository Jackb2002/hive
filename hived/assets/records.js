"use strict";
// Task records (T49, docs/components/dashboard.md#records-t49): the drawer's Records section and
// the search page. A record is text from a session: it is only ever put on the page as text
// (h() and textContent), never as HTML, markdown or a link. Reading needs the token. Both views
// keep their own elements, so a live redraw doesn't lose what is typed or open.
// Uses h, put, token, send, errText, keepFocus, since, plural, enc, cap, taskHref from
// dashboard.js, when called.

const REC_KINDS = [["brief", "Brief"], ["report", "Report"], ["review", "Review"], ["check", "Failed check"]];
const REC_LABEL = Object.fromEntries(REC_KINDS);

async function recGet(url) {
  const r = await fetch(url, { headers: { accept: "application/json", "X-Hive-Token": token() }, cache: "no-store" });
  let data = null;
  try { data = await r.json(); } catch (_) { /* empty or not JSON */ }
  if (!r.ok || !data) {
    const err = new Error((data && data.error) || `${r.status} ${r.statusText}`.trim());
    err.status = r.status;
    throw err;
  }
  return data;
}

function recUrl(project, f) {
  const q = new URLSearchParams();
  for (const [k, v] of Object.entries(f)) if (v) q.set(k, v);
  const base = project ? `/api/projects/${enc(project)}/records` : "/api/records";
  return `${base}?${q}`;
}

/** A list of records that open to their whole text. `withTask` names each one's task. */
function recList(withTask) {
  const open = new Map(); // id -> {text} | {error} | {} while loading
  let records = [];
  const el = h("ul", { class: "records" });

  async function toggle(r) {
    if (open.has(r.id)) open.delete(r.id);
    else {
      const entry = {};
      open.set(r.id, entry);
      draw();
      try { entry.text = (await recGet(`/api/projects/${enc(r.project)}/records/${r.id}`)).text; }
      catch (e) { entry.error = errText(e); }
    }
    draw();
  }

  function item(r) {
    const o = open.get(r.id);
    const who = [r.role, r.level].filter(Boolean).join(" · ");
    return h("li", null,
      h("div", { class: "rec-head" },
        h("button", { class: "tasklink rec-toggle", type: "button", "data-fk": `rec:${r.id}`, "aria-expanded": o ? "true" : "false", onclick: () => toggle(r) },
          `${REC_LABEL[r.kind] || r.kind}${r.versions > 1 ? ` ${r.version} of ${r.versions}` : ""}`),
        withTask ? h("a", { href: taskHref(r.project, r.task), class: "mono" }, `${r.project} ${r.task}`) : null,
        h("span", { class: "faint small" }, who),
        h("span", { class: "faint small", title: r.ts }, since(r.ts)),
        r.cut ? h("span", { class: "badge warn", title: "Too long: the middle was left out" }, "cut") : null,
        r.redacted ? h("span", { class: "badge plain", title: "What looked like a secret was removed before saving" }, `${r.redacted} removed`) : null),
      o
        ? o.error ? h("p", { class: "act-msg bad", role: "alert" }, o.error)
          : o.text == null ? h("p", { class: "muted" }, "Loading…")
          : h("pre", { class: "rec-text" }, o.text)
        : h("div", { class: "rec-extract faint small" }, r.extract));
  }

  function draw() { keepFocus(() => put(el, records.map(item))); }

  return {
    el,
    set(list) {
      records = list;
      for (const id of [...open.keys()]) if (!list.some((r) => r.id === id)) open.delete(id);
      draw();
    },
  };
}

/** The words, kind and (on the search page) task controls; `go` runs on each change. */
function recFilters(fk, withTask, go) {
  const f = { q: "", kind: "", task: "" };
  let timer = null;
  const soon = () => { clearTimeout(timer); timer = setTimeout(go, 300); };
  const field = (key, label, cls) => h("input", {
    type: "search", class: cls, placeholder: label, "aria-label": label, "data-fk": `${fk}:${key}`, autocomplete: "off",
    oninput: (e) => { f[key] = e.target.value.trim(); soon(); },
  });
  const el = h("div", { class: "rec-filters" },
    field("q", "Search words", "rec-words"),
    withTask ? field("task", "Task, such as T3", "rec-task") : null,
    h("select", { "aria-label": "Kind", "data-fk": `${fk}:kind`, onchange: (e) => { f.kind = e.target.value; go(); } },
      h("option", { value: "" }, "Every kind"),
      REC_KINDS.map(([k, label]) => h("option", { value: k }, label))));
  return { el, value: f };
}

// ---------- the drawer's section ----------

let drawerRecords = null;

/** The section for one task. The same element comes back while the same task is open. */
function recordsSection(project, task, stamp) {
  const key = `${project}/${task}`;
  if (!drawerRecords || drawerRecords.key !== key) drawerRecords = makeSection(key, project, task);
  const s = drawerRecords;
  if (s.stamp !== stamp) { s.stamp = stamp; s.load(); }
  return s.el;
}
/** Forgets the section, so opening the task again reads the records again. */
function recordsClosed() { drawerRecords = null; }

function makeSection(key, project, task) {
  const list = recList(false);
  const title = h("h2", null, "Records");
  const note = h("p", { class: "muted small", role: "status" }, "Loading…");
  const danger = h("div", { class: "rec-delete" });
  let seq = 0, asked = false, busy = false, failed = "";

  async function load() {
    const mine = ++seq;
    const f = filters.value;
    try {
      const found = await recGet(recUrl(project, { task, kind: f.kind, q: f.q, limit: 100 }));
      if (mine !== seq) return;
      const filtered = !!(f.kind || f.q);
      danger.hidden = !filtered && !found.total;
      list.set(found.records);
      title.textContent = filtered ? "Records" : `Records · ${found.total}`;
      note.textContent = !found.total ? (filtered ? "Nothing matches." : "No records yet.")
        : found.total > found.records.length ? `The newest ${found.records.length} of ${found.total}. Search to find older ones.` : "";
      note.className = "muted small";
    } catch (e) {
      if (mine !== seq) return;
      note.textContent = `Couldn't read the records. ${errText(e)}`;
      note.className = "act-msg bad";
    }
    note.hidden = !note.textContent;
  }

  async function ask() {
    failed = "";
    try {
      const { total } = await recGet(recUrl(project, { task, limit: 1 }));
      asked = total;
      if (!total) failed = `${task} has no records to delete.`;
    } catch (e) { failed = errText(e); }
    drawDanger("rec:no");
  }
  async function remove() {
    busy = true;
    drawDanger();
    try {
      const { deleted } = await send("DELETE", `/api/projects/${enc(project)}/tasks/${enc(task)}/records`);
      failed = "";
      await load();
      toast(`Deleted ${plural(deleted, "record")} of ${task}`);
    } catch (e) { failed = errText(e); }
    busy = false;
    asked = false;
    drawDanger("rec:delete");
  }
  function drawDanger(focus) {
    put(danger,
      asked
        ? [h("span", null, `Delete all ${plural(asked, "record")} of ${task}? This can't be undone.`),
          h("button", { class: "btn", type: "button", "data-fk": "rec:yes", disabled: busy, onclick: remove }, busy ? "Deleting…" : "Delete"),
          h("button", { class: "btn quiet", type: "button", "data-fk": "rec:no", disabled: busy, onclick: () => { asked = false; drawDanger("rec:delete"); } }, "Keep")]
        : h("button", { class: "btn quiet", type: "button", "data-fk": "rec:delete", onclick: ask }, "Delete records"),
      failed ? h("span", { class: "act-msg bad", role: "alert" }, failed) : null);
    if (focus) danger.querySelector(`[data-fk="${focus}"]`)?.focus({ preventScroll: true });
  }

  const filters = recFilters(`rec:${key}`, false, load);
  drawDanger();
  const el = h("section", { "aria-label": "Records" }, title, filters.el, note, list.el, danger);
  return { key, el, load, stamp: null };
}

// ---------- the search page: #/records and #/p/<name>/records ----------

const recPages = new Map(); // project name ("" for every project) -> {el, load}

function recordsPage(project) {
  const key = project || "";
  let page = recPages.get(key);
  if (!page) {
    const list = recList(true);
    const note = h("p", { class: "muted", role: "status" }, "Searching…");
    let seq = 0;
    const load = async () => {
      const mine = ++seq;
      const f = filters.value;
      try {
        const found = await recGet(recUrl(project, { task: f.task.toUpperCase(), kind: f.kind, q: f.q, limit: 100 }));
        if (mine !== seq) return;
        list.set(found.records);
        note.className = "muted";
        note.textContent = !found.total ? (f.q || f.kind || f.task ? "Nothing found." : "No records yet.")
          : found.total > found.records.length ? `The newest ${found.records.length} of ${found.total}.` : plural(found.total, "record");
      } catch (e) {
        if (mine !== seq) return;
        list.set([]);
        note.className = "act-msg bad";
        note.textContent = `The search failed. ${errText(e)}`;
      }
    };
    const filters = recFilters(`recs:${key}`, true, load);
    const el = h("section", { class: "panel records-page", "aria-label": "Records" },
      h("h2", null, project ? "Records" : "Records · every project"),
      project ? h("p", null, h("a", { href: "#/records" }, "Search every project")) : null,
      filters.el, note, list.el);
    page = { el, load };
    recPages.set(key, page);
  }
  page.load();
  return page.el;
}
