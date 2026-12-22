-- T37: hive rates risk itself (docs/components/organiser.md). A task may be `medium` risk, and
-- keeps why it has its level (`risk_reason`), the level the person set (`risk_person`, the floor
-- for sessions) and why it always asks (`asks`).
--
-- `risk` itself stays `low` or `high`: a session started before the upgrade keeps running the old
-- hived on this file, and that one can't read a board with a third name in it. A task an old
-- hived must not decide on, a medium one or one that always asks, is `risk = 'high'` with its real
-- level, when that isn't high, in `risk_level`.

ALTER TABLE tasks ADD COLUMN risk_level TEXT CHECK (risk_level IS NULL OR risk_level IN ('low','medium'));
ALTER TABLE tasks ADD COLUMN risk_reason TEXT;
ALTER TABLE tasks ADD COLUMN risk_person TEXT CHECK (risk_person IS NULL OR risk_person IN ('low','medium','high'));
ALTER TABLE tasks ADD COLUMN asks TEXT CHECK (asks IS NULL OR asks IN
  ('data-loss','money','outside','security','check','spec','sent-back','proposed'));

-- The person's added tasks reach the organiser only from here on, not the whole old board.
ALTER TABLE delivery_floor ADD COLUMN added INTEGER;
UPDATE delivery_floor SET added = (SELECT COALESCE(MAX(id), 0) FROM events);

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
  JOIN events d ON d.project = r.project AND d.id = json_extract(r.data, '$.event')
    AND d.kind = 'organiser.decided' AND json_extract(d.data, '$.unverified') IS NULL
  WHERE r.project = tasks.project AND r.task = tasks.id AND r.kind = 'decision.returned'
    AND json_extract(r.data, '$.unverified') IS NULL
    AND NOT EXISTS (
      SELECT 1 FROM events e
      WHERE e.project = r.project AND e.task = r.task AND e.kind = 'task.edited' AND e.id > r.id
        AND e.agent = 'you' AND json_extract(e.data, '$.unverified') IS NULL
        AND EXISTS (SELECT 1 FROM json_each(e.data, '$.fields') f WHERE f.value = 'risk')));
