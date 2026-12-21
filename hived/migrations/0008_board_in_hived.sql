-- T24: the board lives only in hived (docs/hived-contract.md#the-board-lives-in-hived-t24).
-- `boards` holds each project's rules and intro (once the `## Rules` and preamble of
-- `.hive/board.md`) and the highest task number given out, so removed ids are never reused.
-- New event kinds: `task.added`, `task.edited`, `task.removed`, `rules.changed`. Same rebuild as
-- 0003, 0005, 0006 and 0007: SQLite can't change a CHECK in place, so `events` is copied with the
-- same columns, ids, AUTOINCREMENT counter and indexes.
-- `board_sync` (the two-way file sync's memory, made at run time) is dropped: nothing syncs now.

CREATE TABLE boards (
  project        TEXT PRIMARY KEY REFERENCES projects(name) ON DELETE CASCADE,
  intro          TEXT NOT NULL DEFAULT '',
  rules          TEXT NOT NULL DEFAULT '[]',   -- JSON list of one-line rules
  last_id        INTEGER NOT NULL DEFAULT 0,   -- highest T<n> ever given out
  imported_from  TEXT,                         -- the board file imported once, if any
  imported_at    TEXT,
  updated_at     TEXT NOT NULL
);

CREATE TABLE events_new (
  id        INTEGER PRIMARY KEY AUTOINCREMENT,
  ts        TEXT NOT NULL,
  project   TEXT NOT NULL,
  kind      TEXT NOT NULL CHECK (kind IN
              ('session.start','session.end','agent.start','agent.stop','task.claim','task.release',
               'task.stage','task.tick','gate.run','review.finding','question.open',
               'question.answered','needs-you','tool.use','merge.approved','settings.changed',
               'action.delivered','project.paused','project.resumed','start.requested',
               'task.added','task.edited','task.removed','rules.changed')),
  task      TEXT,
  agent     TEXT,
  level     TEXT CHECK (level IS NULL OR level IN ('lead','senior','junior')),
  session   TEXT,
  branch    TEXT,
  data      TEXT NOT NULL DEFAULT '{}'      -- JSON object
);
INSERT INTO events_new (id, ts, project, kind, task, agent, level, session, branch, data)
  SELECT id, ts, project, kind, task, agent, level, session, branch, data FROM events;
DELETE FROM sqlite_sequence WHERE name = 'events_new';
INSERT INTO sqlite_sequence (name, seq) SELECT 'events_new', seq FROM sqlite_sequence WHERE name = 'events';
DROP TABLE events;
ALTER TABLE events_new RENAME TO events;
CREATE INDEX events_by_project ON events(project, id);
CREATE INDEX events_by_task ON events(project, task, id);

DROP TABLE IF EXISTS board_sync;
