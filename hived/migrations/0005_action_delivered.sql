-- T17: the `action.delivered` event kind (docs/components/dashboard.md#actions-reach-the-session-theyre-for).
-- Same rebuild as 0003: SQLite can't change a CHECK in place, so `events` is copied with the
-- same columns, ids, AUTOINCREMENT counter and indexes.
--
-- `delivery_floor` holds the highest event id at upgrade time: actions at or below it were
-- taken before delivery existed and are never pending, so an upgrade replays nothing.

CREATE TABLE events_new (
  id        INTEGER PRIMARY KEY AUTOINCREMENT,
  ts        TEXT NOT NULL,
  project   TEXT NOT NULL,
  kind      TEXT NOT NULL CHECK (kind IN
              ('session.start','session.end','agent.start','agent.stop','task.claim','task.release',
               'task.stage','task.tick','gate.run','review.finding','question.open',
               'question.answered','needs-you','tool.use','merge.approved','settings.changed',
               'action.delivered')),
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

CREATE TABLE delivery_floor (event INTEGER NOT NULL);
INSERT INTO delivery_floor (event) SELECT COALESCE(MAX(id), 0) FROM events;
