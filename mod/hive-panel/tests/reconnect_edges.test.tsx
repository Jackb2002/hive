// T10 edge cases: the stream watchdog in hooks/live.ts (follow) against a fake hived.
// A hooked stream arrives as one piece and then ends, and the hook gets no abort signal, so a
// "silent" stream is a hook that sleeps for ten minutes. Written to try to break the change.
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

/** One stream answer: a piece after `at` ms (then the body ends), an HTTP error, a thrown
 * request, or 'silent' (no piece for ten minutes). */
type Stream =
  | { at: number; text: string }
  | { at: number; status: number }
  | { throws: string }
  | 'silent'

/** One snapshot answer: after `delay` ms, a status (default 200 with the state). */
type Snap = { delay?: number; status?: number }

type Opts = {
  /** Stream answer for the n-th stream request (1-based). Default: silent. */
  stream?: (n: number) => Stream
  /** Snapshot answer for the n-th snapshot request (1-based). Default: immediate 200. */
  snap?: (n: number) => Snap
}

function edgeWorld(on: On, o: Opts = {}) {
  const urls: string[] = []
  const snapUrls: string[] = []
  const status: (string | undefined)[] = []
  /** Every file the mod read: the board lives only in hived, so never `.hive/board.md`. */
  const reads: string[] = []
  const clock = mock.clock(on, { now: Date.parse('2026-12-20T10:30:00Z') })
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
    const ok = (v: unknown) => ({ value: { status: 200, ok: true, headers: {}, text: JSON.stringify(v) } })
    if (url === '/api/projects') return ok([{ name: 'kiln', root: `${ROOT}/`, needs_you: 0 }])
    if (url === '/api/projects/kiln') {
      snapUrls.push(url)
      const a = o.snap?.(snapUrls.length) ?? {}
      if (a.delay) await clock.sleep(a.delay)
      if (a.status) return { value: { status: a.status, ok: false, headers: {}, text: '{"error":"down"}' } }
      return ok(STATE)
    }
    if (url.startsWith('/api/projects/kiln/deliveries')) return ok([])
    if (url.startsWith('/api/projects/kiln/stream')) {
      urls.push(url)
      const s = o.stream?.(urls.length) ?? 'silent'
      if (s === 'silent') {
        await clock.sleep(600_000)
        return { value: { status: 200, ok: true, headers: {}, text: '' } }
      }
      if ('throws' in s) throw new Error(s.throws)
      await clock.sleep(s.at)
      if ('status' in s) return { value: { status: s.status, ok: false, headers: {}, text: '' } }
      return { value: { status: 200, ok: true, headers: {}, text: s.text } }
    }
    return { value: { status: 404, ok: false, headers: {}, text: '{"error":"no route"}' } }
  })

  return {
    clock,
    status,
    boardReads: () => reads.filter(p => p.endsWith('/.hive/board.md') || p.endsWith('/.hive/questions.md')),
    streams: () => urls,
    snapshots: () => snapUrls.length,
    reconnectingSeen: () => status.some(s => s?.includes('reconnecting')),
  }
}

type World = ReturnType<typeof edgeWorld>

async function settle(w: World) {
  for (let i = 0; i < 5; i++) await w.clock.settle()
}

async function start($: Parameters<Parameters<typeof test>[1]>[0], w: World) {
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await settle(w)
}

async function advance(w: World, ms: number) {
  await w.clock.advance(ms)
  await settle(w)
}

const EVENT_9 = 'id: 9\ndata: {"kind":"task.stage"}\n\n'

// ---- Timing of the 15 s watchdog ----

test('a silent stream is dropped at exactly 15 s, not a millisecond before', async ($, on) => {
  const w = edgeWorld(on)
  await start($, w)
  expect(w.streams()).toEqual(['/api/projects/kiln/stream?after=3'])
  await advance(w, 14_999)
  expect(w.streams().length).toBe(1)
  await advance(w, 1)
  expect(w.streams()).toEqual(['/api/projects/kiln/stream?after=3', '/api/projects/kiln/stream?after=3'])
})

test('a ping at 10 s is a sign of life: no drop at 10 s, and the 15 s clock restarts from it', async ($, on) => {
  // The first stream answers a ping at 10 s and ends (one piece). Its successor is silent.
  const w = edgeWorld(on, { stream: n => (n === 1 ? { at: 10_000, text: ': ping\n\n' } : 'silent') })
  await start($, w)
  await advance(w, 9_999)
  expect(w.streams().length).toBe(1)
  await advance(w, 1)
  // Reopened at 10 s from the ping, with no backoff and no "reconnecting…".
  expect(w.streams().length).toBe(2)
  expect(w.reconnectingSeen()).toBe(false)
  await advance(w, 14_999)
  expect(w.streams().length).toBe(2)
  await advance(w, 1)
  expect(w.streams().length).toBe(3)
  expect(w.reconnectingSeen()).toBe(true)
})

test('a quiet stream with a ping every 5 s is never dropped', async ($, on) => {
  // Hived's pings are every 5 s. Each ping is one piece that ends its request, so every reopen
  // is a healthy close, never a quiet drop. No "reconnecting…" may show during the minute.
  const w = edgeWorld(on, { stream: () => ({ at: 5_000, text: ': ping\n\n' }) })
  await start($, w)
  for (let i = 0; i < 12; i++) await advance(w, 5_000)
  expect(w.reconnectingSeen()).toBe(false)
  expect(w.streams().every(u => u === '/api/projects/kiln/stream?after=3')).toBe(true)
})

test('repeated silence drops every 15 s with no backoff growth and no hot loop', async ($, on) => {
  const w = edgeWorld(on)
  await start($, w)
  await advance(w, 59_999)
  expect(w.streams().length).toBe(4)
  await advance(w, 1)
  expect(w.streams().length).toBe(5)
})

// ---- after= carries the latest event ----

test('events before a quiet drop: the reopened stream carries the latest event id', async ($, on) => {
  // Stream 1 brings event 9 at 2 s and ends (healthy); stream 2 is silent from 2 s.
  const w = edgeWorld(on, { stream: n => (n === 1 ? { at: 2_000, text: EVENT_9 } : 'silent') })
  await start($, w)
  await advance(w, 2_000)
  expect(w.streams()).toEqual(['/api/projects/kiln/stream?after=3', '/api/projects/kiln/stream?after=9'])
  await advance(w, 14_999)
  expect(w.streams().length).toBe(2)
  await advance(w, 1)
  expect(w.streams()).toEqual([
    '/api/projects/kiln/stream?after=3',
    '/api/projects/kiln/stream?after=9',
    '/api/projects/kiln/stream?after=9',
  ])
})

test('a tool.use event moves after= but does not refetch the snapshot', async ($, on) => {
  const w = edgeWorld(on, { stream: n => (n === 1 ? { at: 0, text: 'id: 5\ndata: {"kind":"tool.use"}\n\n' } : 'silent') })
  await start($, w)
  expect(w.streams()).toEqual(['/api/projects/kiln/stream?after=3', '/api/projects/kiln/stream?after=5'])
  // One snapshot at start, one for the reconnect after the healthy close: no third for tool.use.
  expect(w.snapshots()).toBe(2)
})

test('a garbage event (no numeric id, not JSON) does not corrupt after=', async ($, on) => {
  const w = edgeWorld(on, { stream: n => (n === 1 ? { at: 0, text: 'id: abc\ndata: not json\n\n' } : 'silent') })
  await start($, w)
  expect(w.streams()).toEqual(['/api/projects/kiln/stream?after=3', '/api/projects/kiln/stream?after=3'])
})

test('a 1 MB event and a 1.4 MB ping flood are each one piece: no hang, right after=', async ($, on) => {
  const big = `id: 4\ndata: {"kind":"task.stage","pad":"${'x'.repeat(1_000_000)}"}\n\n`
  const flood = ': ping\n\n'.repeat(200_000)
  const w = edgeWorld(on, {
    stream: n => (n === 1 ? { at: 0, text: big } : n === 2 ? { at: 0, text: flood } : 'silent'),
  })
  await start($, w)
  expect(w.streams()).toEqual([
    '/api/projects/kiln/stream?after=3',
    '/api/projects/kiln/stream?after=4',
    '/api/projects/kiln/stream?after=4',
  ])
  expect(w.reconnectingSeen()).toBe(false)
})

// ---- The watchdog and slow work ----

test('a snapshot that takes 20 s after an event does not make the stream look quiet', async ($, on) => {
  // Hived sent event 9 at once and went on pinging; the panel was busy fetching the snapshot
  // for 20 s. That is not a dead stream: no "reconnecting…", and the next stream starts from 9.
  const w = edgeWorld(on, {
    stream: n => (n === 1 ? { at: 0, text: EVENT_9 } : 'silent'),
    snap: n => (n === 2 ? { delay: 20_000 } : {}),
  })
  await start($, w)
  await advance(w, 14_999)
  expect(w.reconnectingSeen()).toBe(false)
  await advance(w, 5_001)
  expect(w.reconnectingSeen()).toBe(false)
  expect(w.streams()[1]).toBe('/api/projects/kiln/stream?after=9')
})

// ---- Errors that are not quiet ----

test('a stream answered with HTTP 500 is not a quiet drop: it polls, then tries again', async ($, on) => {
  const w = edgeWorld(on, { stream: n => (n === 1 ? { at: 0, status: 500 } : 'silent') })
  await start($, w)
  expect(w.reconnectingSeen()).toBe(false)
  await advance(w, 1_000)
  expect(w.streams().length).toBe(2)
  expect(w.reconnectingSeen()).toBe(false)
})

test('a stream whose request throws is not a quiet drop: it polls, then tries again', async ($, on) => {
  const w = edgeWorld(on, { stream: n => (n === 1 ? { throws: 'socket hang up' } : 'silent') })
  await start($, w)
  expect(w.reconnectingSeen()).toBe(false)
  await advance(w, 1_000)
  expect(w.streams().length).toBe(2)
  expect(w.reconnectingSeen()).toBe(false)
})

// ---- What the pane shows while reconnecting ----

test('both surfaces say reconnecting… while the snapshot is held, not the old state', async ($, on) => {
  const w = edgeWorld(on, { snap: n => (n === 2 ? { delay: 600_000 } : {}) })
  await start($, w)
  await advance(w, 15_000)
  for (const surface of ['terminal', 'desktop'] as const) {
    const ui = await $.ui.mount({ ...PANE, surface })
    expect((await ui.find({ type: 'Text', text: /^reconnecting…/ }))?.text).toBe(
      'reconnecting…',
    )
    expect(await ui.find({ type: 'Text', text: /^Building/ })).toBeFalsy()
    expect(await ui.find({ type: 'Text', text: /From the file|board\.md/ })).toBeFalsy()
    await ui.unmount()
  }
  expect(w.boardReads()).toEqual([])
})

test('once hived answers again the pane leaves reconnecting… and shows live state', async ($, on) => {
  const w = edgeWorld(on, { snap: n => (n === 2 ? { delay: 5_000 } : {}) })
  await start($, w)
  await advance(w, 15_000)
  await advance(w, 4_999)
  let ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  expect((await ui.find({ type: 'Text', text: /^reconnecting…/ }))?.text).toBe(
    'reconnecting…',
  )
  await ui.unmount()
  await advance(w, 1)
  ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  expect(await ui.find({ type: 'Text', text: /reconnecting/ })).toBeFalsy()
  expect((await ui.find({ type: 'Text', text: /^Building/ }))?.text).toBe('Building · 1')
  await ui.unmount()
  expect(w.status[w.status.length - 1]).toContain('kiln ·')
  expect(w.status[w.status.length - 1]).not.toContain('reconnecting')
})

test('a snapshot that fails during the reconnect says hived is not answering, not old state', async ($, on) => {
  // Hived hung, then answers errors: the reconnect found hived down, so the pane says that
  // (with no board), rather than "reconnecting…", hived's old state or the stale board.md.
  const w = edgeWorld(on, { snap: n => (n === 2 ? { status: 502 } : {}) })
  await start($, w)
  await advance(w, 15_000)
  const ui = await $.ui.mount({ ...PANE, surface: 'terminal' })
  expect((await ui.find({ type: 'Text', text: /^hived not answering/ }))?.text).toBe('hived not answering')
  expect(await ui.find({ type: 'Text', text: /^Building/ })).toBeFalsy()
  expect(await ui.find({ type: 'Text', text: /From the file|board\.md/ })).toBeFalsy()
  await ui.unmount()
  expect(w.boardReads()).toEqual([])
})

// ---- kick is not a quiet drop ----

test('/hive-band (which kicks the loop) reconnects at once from the last event, not as quiet', async ($, on) => {
  const w = edgeWorld(on)
  await start($, w)
  await advance(w, 3_000)
  const r = await $.command.run({ command: 'hive-band', args: 'auto' } as never)
  expect(String((r as { text?: string }).text)).toContain('hive band')
  await settle(w)
  expect(w.streams().length).toBe(2)
  expect(w.streams()[1]).toBe('/api/projects/kiln/stream?after=3')
  expect(w.reconnectingSeen()).toBe(false)
})
