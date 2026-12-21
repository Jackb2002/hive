import { expect, test } from 'claude-code/testing'

import { bandText, startRequested } from './views'
import type { ProjectState } from '../types'

// Edge cases for the T13 band line: several requests, none, and requests hived has cleared
// (the task left planned, or was claimed): the band reads each task's `start_requested`.

const task = (id: string, stage: string, at: string | null = null) =>
  ({ id, stage, files: [], depends: [], ready: true, start_requested: at }) as never

const BASE = {
  needs_you: [],
  tasks: [task('T1', 'building'), task('T3', 'planned'), task('T4', 'planned'), task('T5', 'planned'), task('T6', 'review')],
  events: [],
} as unknown as ProjectState
const withTasks = (...tasks: unknown[]) => ({ ...BASE, tasks }) as unknown as ProjectState

test('with no requests the band reads as before', () => {
  expect(startRequested(BASE)).toEqual([])
  expect(bandText(BASE)).toBe('hive · 0 need you')
  expect(bandText({ ...BASE, events: undefined } as unknown as ProjectState)).toBe('hive · 0 need you')
})

test('a request on a task that is no longer planned is not listed', () => {
  const s = withTasks(task('T6', 'review', '2026-12-21T10:00:00Z'))
  expect(startRequested(s)).toEqual([])
  expect(bandText(s)).toBe('hive · 0 need you')
})

test('an older hived with no start_requested field lists nothing', () => {
  const s = withTasks({ id: 'T3', stage: 'planned', files: [], depends: [], ready: true })
  expect(startRequested(s)).toEqual([])
})

test('three requests list all three, comma separated, in the band', () => {
  const s = withTasks(
    task('T3', 'planned', '2026-12-21T10:00:00Z'),
    task('T4', 'planned', '2026-12-21T10:00:01Z'),
    task('T5', 'planned', '2026-12-21T10:00:02Z'),
  )
  expect(bandText(s)).toBe('hive · ▶ start requested: T3, T4, T5')
})

test('the band lists requests in the order they were asked, newest last', () => {
  // T3 was asked again after T5 (its first ask was answered): T5, T3.
  const s = withTasks(task('T3', 'planned', '2026-12-21T10:05:00Z'), task('T5', 'planned', '2026-12-21T10:01:00Z'))
  expect(startRequested(s)).toEqual(['T5', 'T3'])
})
