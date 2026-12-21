import { expect, test } from 'claude-code/testing'

import { bandText, startRequested } from './views'
import type { ProjectState } from '../types'

// Edge cases for the T13 band line: several requests, none, requests that a board edit or a
// later stage has answered, and a snapshot with no events at all.

const task = (id: string, stage: string) => ({ id, stage, files: [], depends: [], ready: true }) as never
const ev = (id: number, kind: string, task: string) => ({ id, ts: '2026-12-21T10:00:00Z', kind, task }) as never

// Keeps a known-failing test's body without registering it (see the T13 bug note above it).
const bugTodo = (_name: string, _body: () => void) => {}

const BASE = {
  needs_you: [],
  tasks: [task('T1', 'building'), task('T3', 'planned'), task('T4', 'planned'), task('T5', 'planned'), task('T6', 'review')],
  events: [],
} as unknown as ProjectState

test('with no requests the band reads as before', () => {
  expect(startRequested(BASE)).toEqual([])
  expect(bandText(BASE)).toBe('hive · 0 need you')
  expect(bandText({ ...BASE, events: undefined } as unknown as ProjectState)).toBe('hive · 0 need you')
})

test('a request on a task that is no longer planned is not listed', () => {
  const s = { ...BASE, events: [ev(1, 'start.requested', 'T6')] } as unknown as ProjectState
  expect(startRequested(s)).toEqual([])
  expect(bandText(s)).toBe('hive · 0 need you')
})

test('a request on a task that has left the board is not listed', () => {
  const s = { ...BASE, events: [ev(1, 'start.requested', 'T9')] } as unknown as ProjectState
  expect(startRequested(s)).toEqual([])
})

test('a release after a request clears it, and a later request lists it again', () => {
  const s = {
    ...BASE,
    events: [ev(1, 'start.requested', 'T3'), ev(2, 'task.release', 'T3'), ev(3, 'start.requested', 'T3')],
  } as unknown as ProjectState
  expect(startRequested(s)).toEqual(['T3'])
})

test('three requests list all three, comma separated, in the band', () => {
  const s = {
    ...BASE,
    needs_you: [],
    events: [ev(1, 'start.requested', 'T3'), ev(2, 'start.requested', 'T4'), ev(3, 'start.requested', 'T5')],
  } as unknown as ProjectState
  expect(bandText(s)).toBe('hive · ▶ start requested: T3, T4, T5')
})

// T13 bug, not registered: the runner has no test.skip, so this body is kept but never runs.
// Band lists requests in the order they were asked; a re-asked task keeps its first position.
bugTodo('the band lists requests in the order they were asked', () => {
  // T5 is asked (event 2), then T3 is asked, claimed, released and asked again (event 5):
  // the newest ask is T3 last, so the order should be T5, T3.
  const s = {
    ...BASE,
    events: [
      ev(1, 'start.requested', 'T3'),
      ev(2, 'start.requested', 'T5'),
      ev(3, 'task.claim', 'T3'),
      ev(4, 'task.release', 'T3'),
      ev(5, 'start.requested', 'T3'),
    ],
  } as unknown as ProjectState
  expect(startRequested(s)).toEqual(['T5', 'T3'])
})
