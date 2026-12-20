-- hived schema v1. Contract: docs/hived-contract.md#storage
-- Stage and event-kind lists must match docs/stages.md and docs/events.md;
-- the tests in src/db.rs check them against the Rust enums.
-- Timestamps are UTC ISO 8601 text (`2026-12-21T10:42:07Z`). JSON columns hold arrays or objects as text.

CREATE TABLE projects (
  name        TEXT PRIMARY KEY,              -- project.name from hive.toml
  root        TEXT NOT NULL,                 -- main checkout path, last seen
  config      TEXT NOT NULL DEFAULT '',      -- hive.toml snapshot
  updated_at  TEXT NOT NULL
);

CREATE TABLE tasks (
  project         TEXT NOT NULL REFERENCES projects(name) ON DELETE CASCADE,
  id              TEXT NOT NULL,             -- T1, T2, … never reused
  title           TEXT NOT NULL,
  stage           TEXT NOT NULL CHECK (stage IN
                    ('backlog','spec','planned','building','verifying','review','needs-you','done','blocked')),
  depends         TEXT NOT NULL DEFAULT '[]', -- JSON array of task ids
  files           TEXT NOT NULL DEFAULT '[]', -- JSON array of glob patterns
  spec            TEXT NOT NULL DEFAULT '',
  done_when       TEXT NOT NULL DEFAULT '[]', -- JSON array of {text, done, manual}
  blocked_from    TEXT CHECK (blocked_from IS NULL OR blocked_from IN
                    ('backlog','spec','planned','building','verifying','review','needs-you','done')),
  blocked_reason  TEXT,
  stage_since     TEXT NOT NULL,             -- when it entered its current stage
  updated_at      TEXT NOT NULL,
  PRIMARY KEY (project, id)
);

-- One row per running agent instance (several implementers can run at once).
CREATE TABLE agents (
  id          INTEGER PRIMARY KEY,
  project     TEXT NOT NULL REFERENCES projects(name) ON DELETE CASCADE,
  role        TEXT NOT NULL,                 -- planner, implementer, reviewer, tester
  level       TEXT NOT NULL CHECK (level IN ('lead','senior','junior')),
  model       TEXT,                          -- opus, sonnet, haiku
  session     TEXT,
  started_at  TEXT NOT NULL,
  stopped_at  TEXT
);

CREATE TABLE assignments (
  id          INTEGER PRIMARY KEY,
  project     TEXT NOT NULL,
  task        TEXT NOT NULL,
  agent       INTEGER NOT NULL REFERENCES agents(id),
  session     TEXT,
  branch      TEXT NOT NULL,
  worktree    TEXT,
  started_at  TEXT NOT NULL,
  ended_at    TEXT,
  end_reason  TEXT CHECK (end_reason IS NULL OR end_reason IN ('released','done','abandoned')),
  FOREIGN KEY (project, task) REFERENCES tasks(project, id) ON DELETE CASCADE
);
-- The atomic claim: at most one open assignment per task.
CREATE UNIQUE INDEX assignments_one_open ON assignments(project, task) WHERE ended_at IS NULL;

-- Append-only. `id` is the stream cursor (SSE `id:` / Last-Event-ID).
-- No foreign keys: hooks may send events before a project is registered, and imports replay old files.
CREATE TABLE events (
  id        INTEGER PRIMARY KEY AUTOINCREMENT,
  ts        TEXT NOT NULL,
  project   TEXT NOT NULL,
  kind      TEXT NOT NULL CHECK (kind IN
              ('session.start','session.end','agent.start','agent.stop','task.claim','task.release',
               'task.stage','gate.run','review.finding','question.open','question.answered',
               'needs-you','tool.use')),
  task      TEXT,
  agent     TEXT,
  level     TEXT CHECK (level IS NULL OR level IN ('lead','senior','junior')),
  session   TEXT,
  branch    TEXT,
  data      TEXT NOT NULL DEFAULT '{}'      -- JSON object
);
CREATE INDEX events_by_project ON events(project, id);
CREATE INDEX events_by_task ON events(project, task, id);

CREATE TABLE questions (
  project      TEXT NOT NULL REFERENCES projects(name) ON DELETE CASCADE,
  id           TEXT NOT NULL,                -- Q1, Q2, … never reused
  text         TEXT NOT NULL,
  task         TEXT,                         -- an open question with a task puts it in needs-you
  about        TEXT NOT NULL DEFAULT 'project' CHECK (about IN ('project','hive')),
  context      TEXT,
  status       TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open','answered')),
  answer       TEXT,
  raised_at    TEXT NOT NULL,
  answered_at  TEXT,
  PRIMARY KEY (project, id)
);
