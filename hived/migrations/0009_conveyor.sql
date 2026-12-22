-- T21: conveyor mode (docs/components/organiser.md). `tasks.risk` is how risky a task is
-- (`low` or `high`; none counts as high). New event kinds: `organiser.decided` and
-- `decision.returned`. Same rebuild as 0008: SQLite can't change a CHECK in place, so `events`
-- is copied with the same columns, ids, AUTOINCREMENT counter and indexes.

ALTER TABLE tasks ADD COLUMN risk TEXT CHECK (risk IS NULL OR risk IN ('low','high'));

CREATE TABLE events_new (
  id        INTEGER PRIMARY KEY AUTOINCREMENT,
  ts        TEXT NOT NULL,
  project   TEXT NOT NULL,
  kind      TEXT NOT NULL CHECK (kind IN
              ('session.start','session.end','agent.start','agent.stop','task.claim','task.release',
               'task.stage','task.tick','gate.run','review.finding','question.open',
               'question.answered','needs-you','tool.use','merge.approved','settings.changed',
               'action.delivered','project.paused','project.resumed','start.requested',
               'task.added','task.edited','task.removed','rules.changed',
               'organiser.decided','decision.returned')),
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
