-- T37: hive rates risk itself (docs/components/organiser.md). `tasks.risk` gains `medium`, and a
-- task keeps why it has its level (`risk_reason`), the level the person set (`risk_person`, the
-- floor for sessions) and why it always asks (`asks`). `tasks` is changed in place, not rebuilt:
-- `assignments` has a foreign key to it and foreign keys are on.

ALTER TABLE tasks ADD COLUMN risk_new TEXT CHECK (risk_new IS NULL OR risk_new IN ('low','medium','high'));
UPDATE tasks SET risk_new = risk;
ALTER TABLE tasks DROP COLUMN risk;
ALTER TABLE tasks RENAME COLUMN risk_new TO risk;

ALTER TABLE tasks ADD COLUMN risk_reason TEXT;
ALTER TABLE tasks ADD COLUMN risk_person TEXT CHECK (risk_person IS NULL OR risk_person IN ('low','medium','high'));
ALTER TABLE tasks ADD COLUMN asks TEXT CHECK (asks IS NULL OR asks IN
  ('data-loss','money','outside','security','check','spec','sent-back'));

-- A level is the person's where the latest trusted event that set it is theirs: the last edit of
-- `risk`, else the adding of the task.
UPDATE tasks SET risk_person = risk
WHERE risk IS NOT NULL
  AND COALESCE(
        (SELECT COALESCE(e.agent, '') FROM events e
         WHERE e.project = tasks.project AND e.task = tasks.id AND e.kind = 'task.edited'
           AND json_extract(e.data, '$.unverified') IS NULL
           AND EXISTS (SELECT 1 FROM json_each(e.data, '$.fields') f WHERE f.value = 'risk')
         ORDER BY e.id DESC LIMIT 1),
        (SELECT COALESCE(e.agent, '') FROM events e
         WHERE e.project = tasks.project AND e.task = tasks.id AND e.kind = 'task.added'
           AND json_extract(e.data, '$.unverified') IS NULL
         ORDER BY e.id DESC LIMIT 1),
        '') = 'you';

-- A decision sent back still asks, until the person has set the level since.
UPDATE tasks SET asks = 'sent-back'
WHERE EXISTS (
  SELECT 1 FROM events r
  WHERE r.project = tasks.project AND r.task = tasks.id AND r.kind = 'decision.returned'
    AND json_extract(r.data, '$.unverified') IS NULL
    AND NOT EXISTS (
      SELECT 1 FROM events e
      WHERE e.project = r.project AND e.task = r.task AND e.kind = 'task.edited' AND e.id > r.id
        AND e.agent = 'you' AND json_extract(e.data, '$.unverified') IS NULL
        AND EXISTS (SELECT 1 FROM json_each(e.data, '$.fields') f WHERE f.value = 'risk')));
