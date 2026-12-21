import { expect, test } from 'claude-code/testing'

import { errorLine, pickPort, pickTokenFile } from './api'
import { parseCommand } from './actions'
import { itemLine, liveStatusLine, nextBackoff, parseSse } from './live'
import { mainCheckout, matchProject } from './project'
import { bandText, startRequested } from './views'
import type { ProjectState, ProjectSummary } from '../types'

const PROJECTS: ProjectSummary[] = [
  { name: 'kiln', root: '/Users/me/kiln/', needs_you: 0 },
  { name: 'kiln-docs', root: '/Users/me/kiln/docs/site', needs_you: 0 },
  { name: 'hive', root: '/Users/me/hive', needs_you: 0 },
]

test('a worktree inside the main folder matches its project', () => {
  expect(matchProject(PROJECTS, '/Users/me/kiln/.claude/worktrees/t3-procmon')?.name).toBe('kiln')
  expect(matchProject(PROJECTS, '/Users/me/kiln')?.name).toBe('kiln')
  // The longest root wins, and only whole path parts count.
  expect(matchProject(PROJECTS, '/Users/me/kiln/docs/site/src')?.name).toBe('kiln-docs')
  expect(matchProject(PROJECTS, '/Users/me/kilnx')).toBeUndefined()
})

test('a worktree outside the main folder matches through git', () => {
  expect(matchProject(PROJECTS, '/tmp/wt/t3')).toBeUndefined()
  const main = mainCheckout('/Users/me/kiln/.git\n', '/tmp/wt/t3')
  expect(main).toBe('/Users/me/kiln')
  expect(matchProject(PROJECTS, main)?.name).toBe('kiln')
  // In the main checkout git answers a relative `.git`.
  expect(mainCheckout('.git', '/Users/me/hive/')).toBe('/Users/me/hive')
})

test('SSE events parse across chunk boundaries', () => {
  const a = parseSse('id: 4\ndata: {"kind":"task.st')
  expect(a.events).toEqual([])
  const b = parseSse(`${a.rest}age"}\n\n:\n\nid: 5\r\ndata: {"kind":"needs-you"}\r\n\r\nid: 6\nda`)
  expect(b.events).toEqual([
    { id: 4, data: '{"kind":"task.stage"}' },
    { id: 5, data: '{"kind":"needs-you"}' },
  ])
  expect(b.rest).toBe('id: 6\nda')
})

test('backoff doubles from 1 s to 30 s', () => {
  expect(nextBackoff(0)).toBe(1000)
  expect(nextBackoff(1000)).toBe(2000)
  expect(nextBackoff(16000)).toBe(30000)
  expect(nextBackoff(30000)).toBe(30000)
})

test('port and token file follow the settings, then the environment', () => {
  expect(pickPort(0, undefined)).toBe(7473)
  expect(pickPort(0, '7499')).toBe(7499)
  expect(pickPort(7500, '7499')).toBe(7500)
  expect(pickPort(0, 'nope')).toBe(7473)
  expect(pickTokenFile('', undefined, '/Users/me')).toBe('/Users/me/.hive/token')
  expect(pickTokenFile('', '/tmp/x/hive.db', '/Users/me')).toBe('/tmp/x/token')
  expect(pickTokenFile('/t', '/tmp/x/hive.db', '/Users/me')).toBe('/t')
})

test("a route's error text is shown", () => {
  expect(errorLine(409, '{"error":"T4 is already approved"}')).toBe('T4 is already approved')
  expect(errorLine(401, '{"error":"wrong X-Hive-Token"}')).toBe('token refused: wrong X-Hive-Token')
  expect(errorLine(0, '')).toBe('hived not running')
  expect(errorLine(500, '')).toBe('hived answered 500')
})

test('commands parse their arguments', () => {
  expect(parseCommand('hive-tick', 't4 2')).toEqual({ kind: 'tick', task: 'T4', item: 2 })
  expect(parseCommand('hive-tick', 'T4')).toBe('Usage: /hive-tick T4 2')
  expect(parseCommand('hive-approve', 'T4')).toEqual({ kind: 'approve', task: 'T4' })
  expect(parseCommand('hive-approve', 'T4 ship it')).toEqual({ kind: 'approve', task: 'T4', note: 'ship it' })
  expect(parseCommand('hive-answer', 'Q3 use MenuBarExtra')).toEqual({
    kind: 'answer',
    question: 'Q3',
    text: 'use MenuBarExtra',
  })
  expect(parseCommand('hive-answer', 'Q3')).toBe('Usage: /hive-answer Q3 <your answer>')
})

const STATE: ProjectState = {
  name: 'kiln',
  root: '/Users/me/kiln/',
  tasks: [
    task('T2', 'needs-you', [{ text: 'Manual check: icon shows', done: false, manual: true }]),
    task('T3', 'building', []),
    task('T4', 'needs-you', []),
    { ...task('T5', 'planned', []), ready: true },
  ],
  needs_you: [
    { reason: 'manual-check', task: 'T2', question: null, detail: '', since: '' },
    { reason: 'merge', task: 'T4', question: null, detail: 'ready to merge', since: '' },
  ],
  open_questions: [],
}

function task(id: string, stage: string, done_when: ProjectState['tasks'][number]['done_when']) {
  return {
    id,
    title: id,
    stage,
    depends: [],
    owner: null,
    files: [],
    spec: '',
    done_when,
    role: null,
    ready: false,
    claim: null,
    stage_since: '2026-12-20T10:00:00Z',
    blocked_reason: null,
  }
}

test('status line and band text read from hived', () => {
  expect(liveStatusLine(STATE)).toBe('kiln · 1 building · 2 need you · 1 ready')
  expect(itemLine(STATE.needs_you[0], STATE)).toBe('T2 1 manual check')
  expect(bandText(STATE)).toBe('hive · 2 need you · T4 ready to merge')
})

test('the band lists planned tasks asked to start until they are claimed (T13)', () => {
  const ev = (kind: string, task: string, id: number) => ({ id, ts: '2026-12-21T10:00:00Z', kind, task }) as never
  const planned = (id: string) => ({ ...STATE.tasks[0], id, stage: 'planned' })
  const base = { ...STATE, needs_you: [], tasks: [planned('T3'), planned('T5')] }
  const asked = { ...base, events: [ev('start.requested', 'T3', 1)] }
  expect(startRequested(asked)).toEqual(['T3'])
  expect(bandText(asked)).toBe('hive · ▶ T3 start requested')
  const two = { ...base, events: [ev('start.requested', 'T3', 1), ev('start.requested', 'T5', 2)] }
  expect(bandText(two)).toBe('hive · ▶ start requested: T3, T5')
  // A claim after the request answers it; so does the task leaving planned.
  const claimed = { ...two, events: [...two.events, ev('task.claim', 'T3', 3)] }
  expect(startRequested(claimed)).toEqual(['T5'])
  const moved = { ...two, tasks: [planned('T3'), { ...planned('T5'), stage: 'building' }] }
  expect(startRequested(moved)).toEqual(['T3'])
  // With people to look at, the start line follows theirs.
  expect(bandText({ ...STATE, events: [ev('start.requested', 'T3', 1)], tasks: [...STATE.tasks, planned('T3')] })).toBe(
    'hive · 2 need you · T4 ready to merge · ▶ T3 start requested',
  )
})
