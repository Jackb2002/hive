// T10: a stream that goes quiet (no event, no `: ping`) for 15 s is dropped and opened again
// from `after=` the last event, and the pane says "reconnecting…" instead of showing old state.
import { expect, mock, test } from 'claude-code/testing'
import type { On } from 'claude-code'

import { fixturePath } from '../hooks/testpath'

const ROOT = '/Users/me/kiln'

const STATE = {
  name: 'kiln',
  root: `${ROOT}/`,
  tasks: [
    {
      id: 'T3',
      title: 'title T3',
      stage: 'building',
      depends: [],
      owner: null,
      files: [],
      spec: '',
      done_when: [],
      role: null,
      ready: false,
      claim: null,
      stage_since: '2026-12-20T10:00:00Z',
      blocked_reason: null,
      approved: false,
    },
  ],
  agents: [],
  needs_you: [],
  open_questions: [],
  events: [{ id: 3, ts: '', project: 'kiln', kind: 'task.stage' }],
}

const BOARD = `# Board: kiln

## T3: From the file
- status: building
- depends: none
- owner: none
`

const PANE = {
  plugin: 'hive-panel',
  component: 'Pane',
  requestId: 'hive-board',
  props: {
    title: 'hive',
    isFocused: false,
    bodyColumns: 120,
    placement: 'dock',
    scroll: { offset: 0, bodyRows: 40 },
    view: {},
  },
} as const

/**
 * A fake hived whose first stream brings one event and then goes silent (it would answer
 * only after ten minutes); later streams stay open and silent too, until the test lets
 * hived answer snapshots again.
 */
function world(on: On) {
  const urls: string[] = []
  const status: (string | undefined)[] = []
  /** Every file the mod read: the board lives only in hived, so never `.hive/board.md`. */
  const reads: string[] = []
  const clock = mock.clock(on, { now: Date.parse('2026-12-20T10:30:00Z') })
  let snapshots = true
  let streams = 0
  mock.env(on, { HOME: '/Users/me' })
  on('session.root', () => ({ value: ROOT }))
  on('session.start', (_, e) => ({ cwd: e.cwd }))
  on('process.run', () => ({ value: { exitCode: 0, stdout: `${ROOT}/.git\n`, stderr: '' } }))
  on('mcp.call', () => {
    throw new Error('no app session tools here')
  })
  on('fs.read', (_, e) => {
    const path = fixturePath(e.path)
    reads.push(path)
    if (path === '/Users/me/.hive/token') return { value: 'tok1' }
    // A stale board file is still there: reconnecting must not fall back to it.
    if (path.endsWith('/.hive/board.md')) return { value: BOARD }
    throw new Error(`ENOENT ${path}`)
  })
  on('command.register', (_, e) => ({ value: { command: e.name } }))
  on('command.list', () => ({ value: [] }) as never)
  on('ui.open', () => ({ value: { isPlaced: true } }))
  on('ui.status', (_, e) => {
    status.push(e.text)
    return { value: undefined }
  })
  on('ui.toast', () => ({ value: undefined }))
  on('ui.notify', () => ({ value: { isSent: true } }))
  on('http.fetch', async (_, e) => {
    const url = e.url.replace('http://127.0.0.1:7473', '')
    urls.push(url)
    const ok = (v: unknown) => ({ value: { status: 200, ok: true, headers: {}, text: JSON.stringify(v) } })
    if (url === '/api/projects') return ok([{ name: 'kiln', root: `${ROOT}/`, needs_you: 0 }])
    if (url === '/api/projects/kiln') {
      if (!snapshots) await clock.sleep(600_000)
      return ok(STATE)
    }
    if (url.startsWith('/api/projects/kiln/deliveries')) return ok([])
    if (url.startsWith('/api/projects/kiln/stream')) {
      streams++
      // Silent: no piece until long after the watchdog gives up on it.
      await clock.sleep(600_000)
      const text = streams === 1 ? 'id: 7\ndata: {"kind":"task.stage"}\n\n' : ': ping\n\n'
      return { value: { status: 200, ok: true, headers: {}, text } }
    }
    return { value: { status: 404, ok: false, headers: {}, text: '{"error":"no route"}' } }
  })

  return {
    clock,
    status,
    boardReads: () => reads.filter(p => p.endsWith('/.hive/board.md') || p.endsWith('/.hive/questions.md')),
    streams: () => urls.filter(u => u.includes('/stream')),
    holdSnapshots: () => {
      snapshots = false
    },
  }
}

test('a stream quiet for 15 s is dropped and reopened with after=, showing reconnecting…', async ($, on) => {
  const w = world(on)
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  for (let i = 0; i < 5; i++) await w.clock.settle()
  expect(w.streams()).toEqual(['/api/projects/kiln/stream?after=3'])

  // 14 s of silence: still the same stream.
  await w.clock.advance(14_000)
  expect(w.streams().length).toBe(1)

  // Past 15 s: hived is slow to answer the snapshot, so the pane says it is reconnecting,
  // with neither the old state nor the stale board.md.
  w.holdSnapshots()
  await w.clock.advance(1_500)
  for (let i = 0; i < 5; i++) await w.clock.settle()
  expect(w.status).toContain('kiln · reconnecting…')
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  expect((await ui.find({ type: 'Text', text: /^reconnecting…/ }))?.text).toBe(
    'reconnecting…',
  )
  expect(await ui.find({ type: 'Text', text: /^Building/ })).toBeFalsy()
  expect(await ui.find({ type: 'Text', text: /From the file|board\.md/ })).toBeFalsy()
  await ui.unmount()
  expect(w.boardReads()).toEqual([])
})

test('after a quiet drop the stream reconnects at once from the last event', async ($, on) => {
  const w = world(on)
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  for (let i = 0; i < 5; i++) await w.clock.settle()

  await w.clock.advance(15_500)
  for (let i = 0; i < 5; i++) await w.clock.settle()
  // The snapshot answered, so a second stream opened from the same last event, with no backoff.
  expect(w.streams()).toEqual(['/api/projects/kiln/stream?after=3', '/api/projects/kiln/stream?after=3'])
  expect(w.status[w.status.length - 1]).not.toContain('reconnecting')

  // And that one too is dropped after another quiet 15 s.
  await w.clock.advance(15_500)
  for (let i = 0; i < 5; i++) await w.clock.settle()
  expect(w.streams().length).toBe(3)
})
