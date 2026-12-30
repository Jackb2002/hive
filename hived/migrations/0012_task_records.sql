-- T49: each task's brief, report, reviews and failed checks, kept to learn from
-- (docs/components/handover.md#task-records). Additive: no table is rebuilt, events untouched.
-- No foreign keys: a removed, released or sent-back task keeps its records.
CREATE TABLE records (
  id        INTEGER PRIMARY KEY AUTOINCREMENT,
  project   TEXT NOT NULL,
  task      TEXT NOT NULL,
  kind      TEXT NOT NULL CHECK (kind IN ('brief','report','review','check')),
  ts        TEXT NOT NULL,
  role      TEXT NOT NULL,
  level     TEXT CHECK (level IS NULL OR level IN ('lead','senior','junior')),
  session   TEXT,
  branch    TEXT,
  body      TEXT NOT NULL,            -- secrets removed, then cut to the size limit
  bytes     INTEGER NOT NULL,         -- size of the text as sent
  cut       INTEGER NOT NULL DEFAULT 0 CHECK (cut IN (0,1)),
  redacted  INTEGER NOT NULL DEFAULT 0,  -- how many things were removed
  sent_key  TEXT                      -- the sender's random id, so a second send adds nothing
);
CREATE INDEX records_by_task ON records(project, task, id);
CREATE UNIQUE INDEX records_by_key ON records(project, sent_key) WHERE sent_key IS NOT NULL;

-- Which finished briefs were imported, once each for ever.
CREATE TABLE record_imports (
  project  TEXT NOT NULL,
  file     TEXT NOT NULL,
  at       TEXT NOT NULL,
  PRIMARY KEY (project, file)
);

-- When a task's records were last deleted: an older one that arrives later is not saved.
CREATE TABLE record_deletions (
  project  TEXT NOT NULL,
  task     TEXT NOT NULL,
  at       TEXT NOT NULL,
  PRIMARY KEY (project, task)
);
