-- v2 (roles): the task's role, the kind of job (docs/roles.md). NULL means the default,
-- the Developer. The list must match `Role` in src/model.rs; a test checks it.
ALTER TABLE tasks ADD COLUMN role TEXT CHECK (role IS NULL OR role IN
  ('product','architect','designer','developer','tester','reviewer','analyst','writer'));
