// The panel against a fake hived: every route the mod calls is answered by an `http.fetch` hook.
import { expect, mock, test } from 'claude-code/testing'
import type { On } from 'claude-code'

import { fixturePath } from './testpath'

const ROOT = '/Users/me/kiln'

const STATE = {
  name: 'kiln',
  root: `${ROOT}/`,
  tasks: [
    task('T2', 'needs-you', [
      { text: 'tests pass', done: true, manual: false },
      { text: 'Manual check: the icon shows', done: false, manual: true },
    ]),
    { ...task('T3', 'building', []), claim: { agent: 'implementer', level: 'senior', branch: 't3-procmon', session: null, since: '' } },
    task('T4', 'needs-you', []),
  ],
  agents: [],
  needs_you: [
    { reason: 'manual-check', task: 'T2', question: null, detail: '', since: '' },
    { reason: 'answer', task: 'T3', question: 'Q1', detail: 'Q1: which?', since: '' },
    { reason: 'merge', task: 'T4', question: null, detail: 'ready to merge', since: '' },
  ],
  open_questions: [{ id: 'Q1', text: 'NSStatusItem or MenuBarExtra?', task: 'T3', status: 'open', answer: null, raised_at: '', context: 'docs/x.md\n- MenuBarExtra: simpler\n- NSStatusItem: more control' }],
  events: [{ id: 3, ts: '', project: 'kiln', kind: 'task.stage' }],
}

function task(id: string, stage: string, done_when: { text: string; done: boolean; manual: boolean }[]) {
  return {
    id,
    title: `title ${id}`,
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
    approved: false,
  }
}

const BOARD = `# Board: kiln

## T1: Core contract
- status: done
- depends: none
- owner: none

## T2: Menu-bar host
- status: building
- depends: T1
- owner: t2-host
`

type Call = { method: string; url: string; token: string; body: unknown }

/** A fake hived on 7473 and the rest of the world the loop reads. */
function world(on: On, o: { root?: string; down?: boolean; tokens?: string[]; skills?: boolean; main?: string } = {}) {
  const calls: Call[] = []
  /** Every file the mod read: the board lives only in hived, so never `.hive/board.md`. */
  const reads: string[] = []
  const toasts: string[] = []
  const prompts: string[] = []
  const tokens = [...(o.tokens ?? ['tok1'])]
  let tokenReads = 0
  let streams = 0
  const clock = mock.clock(on, { now: Date.parse('2026-12-20T10:30:00Z') })
  mock.env(on, { HOME: '/Users/me' })
  on('session.root', () => ({ value: o.root ?? ROOT }))
  on('session.start', (_, e) => ({ cwd: e.cwd }))
  on('process.run', (_, e) =>
    e.argv[0] === 'git'
      ? { value: { exitCode: 0, stdout: `${o.main ?? ROOT}/.git\n`, stderr: '' } }
      : { value: { exitCode: 0, stdout: '', stderr: '' } },
  )
  on('mcp.call', () => {
    throw new Error('no app session tools here')
  })
  on('fs.read', (_, e) => {
    const path = fixturePath(e.path)
    reads.push(path)
    if (path === '/Users/me/.hive/token') {
      const t = tokens[Math.min(tokenReads, tokens.length - 1)]
      tokenReads++
      return { value: t }
    }
    // A stale board file is still there: the pane must not show it.
    if (path.endsWith('/.hive/board.md')) return { value: BOARD }
    throw new Error(`ENOENT ${path}`)
  })
  on('command.register', (_, e) => ({ value: { command: e.name } }))
  on('ui.open', () => ({ value: { isPlaced: true } }))
  on('ui.status', () => ({ value: undefined }))
  on('ui.toast', (_, e) => {
    toasts.push(e.text)
    return { value: undefined }
  })
  on('ui.notify', () => ({ value: { isSent: true } }))
  on('command.list', () => ({
    value: (o.skills === false ? [] : ['hive:merge', 'hive:organise']).map(name => ({ name, description: '' })),
  }) as never)
  on('command.run', (_, e) => {
    prompts.push(`/${e.command} ${e.args}`.trim())
    return { text: '' }
  })
  on('http.fetch', (_, e) => {
    if (o.down) throw new Error('connection refused')
    const url = e.url.replace('http://127.0.0.1:7473', '')
    const method = e.init?.method ?? 'GET'
    const token = e.init?.headers?.['x-hive-token'] ?? ''
    const body = e.init?.body ? JSON.parse(String(e.init.body)) : undefined
    calls.push({ method, url, token, body })
    const ok = (v: unknown) => ({ value: { status: 200, ok: true, headers: {}, text: JSON.stringify(v) } })
    if (method === 'POST') {
      // The token that counts is the last one in the list (hived made a new one).
      if (token !== tokens[tokens.length - 1]) {
        return { value: { status: 401, ok: false, headers: {}, text: '{"error":"wrong X-Hive-Token"}' } }
      }
      if (url.endsWith('/T4/approve')) {
        return { value: { status: 409, ok: false, headers: {}, text: '{"error":"T4 is already approved"}' } }
      }
      return ok(task('T2', 'needs-you', []))
    }
    if (url === '/api/projects') return ok([{ name: 'kiln', root: `${o.main ?? ROOT}/`, needs_you: 3 }])
    if (url === '/api/projects/kiln') return ok(STATE)
    if (url.startsWith('/api/projects/kiln/events')) {
      return ok([{ id: 4, ts: '2026-12-20T10:00:05Z', project: 'kiln', kind: 'task.claim', task: 'T3', data: { branch: 't3-procmon' } }])
    }
    if (url.startsWith('/api/projects/kiln/stream')) {
      streams++
      // The first stream brings two events (one a tool call), then ends; the next fails,
      // so the loop parks in its polling wait on the mocked clock.
      if (streams === 1) {
        return {
          value: {
            status: 200,
            ok: true,
            headers: {},
            text: 'id: 6\ndata: {"kind":"tool.use"}\n\n: ping\n\nid: 7\ndata: {"kind":"task.stage"}\n\n',
          },
        }
      }
      return { value: { status: 500, ok: false, headers: {}, text: '' } }
    }
    return { value: { status: 404, ok: false, headers: {}, text: '{"error":"no route"}' } }
  })

  return { calls, reads, toasts, prompts, clock, tokenReads: () => tokenReads }
}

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

const BAND = {
  plugin: 'hive-panel',
  component: 'AbovePrompt',
  requestId: 'band',
  props: { hasSurvey: false, isCollapsed: false, isWorking: false },
} as const

async function start($: Parameters<Parameters<typeof test>[1]>[0], w: ReturnType<typeof world>) {
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  for (let i = 0; i < 5; i++) await w.clock.settle()
}

test('the pane follows hived: snapshot, stream, reconnect with after=', async ($, on) => {
  const w = world(on)
  await start($, w)
  const streams = w.calls.filter(c => c.url.includes('/stream'))
  expect(streams.map(c => c.url)).toEqual([
    '/api/projects/kiln/stream?after=3',
    '/api/projects/kiln/stream?after=7',
  ])
  // One at start, one for the task.stage event (none for tool.use), one on reconnect.
  expect(w.calls.filter(c => c.url === '/api/projects/kiln').length).toBe(3)

  for (const surface of ['terminal', 'desktop'] as const) {
    const ui = await $.ui.mount({ ...PANE, surface })
    expect((await ui.find({ type: 'Text', text: /^Needs you/ }))?.text).toBe('Needs you · 3')
    expect(await ui.find({ key: 'tick:T2:2' })).toBeTruthy()
    expect(await ui.find({ key: 'approve:T4' })).toBeTruthy()
    expect((await ui.find({ type: 'Text', text: /^Building/ }))?.text).toBe('Building · 1')
    expect((await ui.find({ type: 'Text', text: /t3-procmon/ }))?.text).toBe('t3-procmon · 30m')
    expect((await ui.find({ type: 'Text', text: /Senior/ }))?.text).toBe('Developer · Senior')
    await ui.unmount()
  }
})

test('each action calls its route with the token', async ($, on) => {
  const w = world(on)
  await start($, w)
  const posts = () => w.calls.filter(c => c.method === 'POST')

  const tick = await $.command.run({ command: 'hive-tick', args: 'T2 2' } as never)
  expect((tick as { text: string }).text).toBe('T2 item 2 ticked')
  expect(posts().at(-1)).toEqual({ method: 'POST', url: '/api/projects/kiln/tasks/T2/tick', token: 'tok1', body: { item: 2, done: true } })

  await $.command.run({ command: 'hive-answer', args: 'Q1 use MenuBarExtra' } as never)
  expect(posts().at(-1)).toEqual({ method: 'POST', url: '/api/projects/kiln/questions/Q1/answer', token: 'tok1', body: { text: 'use MenuBarExtra' } })

  // A 409 comes back as the route's own words.
  const approve = await $.command.run({ command: 'hive-approve', args: 'T4 looks good' } as never)
  expect((approve as { text: string }).text).toBe('T4 is already approved')
  expect(posts().at(-1)?.body).toEqual({ note: 'looks good' })

  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  // Send back takes the reason typed in the merge item's input.
  await ui.input({ key: 'back:T4', text: 'tests are flaky', kind: 'change' })
  await ui.press({ key: 'send-back:T4' })
  expect(posts().at(-1)).toEqual({ method: 'POST', url: '/api/projects/kiln/tasks/T4/move', token: 'tok1', body: { to: 'building', reason: 'tests are flaky' } })
  // A short option from the question's context is a button that answers with its text.
  expect(await ui.find({ key: 'opt:Q1:MenuBarExtra: simpler' })).toBeTruthy()
  await ui.press({ key: 'opt:Q1:NSStatusItem: more control' })
  expect(posts().at(-1)?.body).toEqual({ text: 'NSStatusItem: more control' })
  // Answer from the pane: typed, then the button.
  await ui.input({ key: 'ans:Q1', text: 'MenuBarExtra', kind: 'change' })
  await ui.press({ key: 'answer:Q1' })
  expect(posts().at(-1)?.body).toEqual({ text: 'MenuBarExtra' })

  // Task detail: its done-when list and timeline, Release, then Back.
  await ui.press({ key: 'open:T3' })
  expect((await ui.find({ type: 'Text', text: /claimed on t3-procmon/ }))?.text).toMatch(/claimed on t3-procmon/)
  expect(w.calls.some(c => c.url === '/api/projects/kiln/events?task=T3&limit=50')).toBe(true)
  await ui.press({ key: 'release:T3' })
  expect(posts().at(-1)).toEqual({ method: 'POST', url: '/api/projects/kiln/tasks/T3/release', token: 'tok1', body: {} })
  await ui.press({ key: 'back' })
  expect(await ui.find({ key: 'approve:T4' })).toBeTruthy()
  await ui.unmount()
})

test('a 401 reads the token file again and retries once', async ($, on) => {
  const w = world(on, { tokens: ['old', 'new'] })
  await start($, w)
  const r = await $.command.run({ command: 'hive-tick', args: 'T2 2' } as never)
  expect((r as { text: string }).text).toBe('T2 item 2 ticked')
  const posts = w.calls.filter(c => c.method === 'POST')
  expect(posts.map(c => c.token)).toEqual(['old', 'new'])
  expect(w.tokenReads()).toBe(2)
})

test('with hived down the pane says so and how to start it, with no board', async ($, on) => {
  const w = world(on, { down: true })
  await start($, w)
  for (const surface of ['terminal', 'desktop'] as const) {
    const ui = await $.ui.mount({ ...PANE, surface })
    expect((await ui.find({ type: 'Text', text: /^hived not running/ }))?.text).toBe('hived not running')
    expect((await ui.find({ type: 'Text', text: /run `hived` in a terminal/ }))?.text).toMatch(/hive plugin on/)
    expect(await ui.find({ type: 'Text', text: /Menu-bar host|read-only|board\.md/ })).toBeUndefined()
    expect(await ui.find({ type: 'Button' })).toBeUndefined()
    await ui.unmount()
  }
  expect(w.reads.filter(p => p.endsWith('/.hive/board.md') || p.endsWith('/.hive/questions.md'))).toEqual([])
})

test('live, the pane never reads the board files either', async ($, on) => {
  const w = world(on)
  await start($, w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  expect((await ui.find({ type: 'Text', text: /^Building/ }))?.text).toBe('Building · 1')
  await ui.unmount()
  expect(w.reads.filter(p => p.endsWith('/.hive/board.md') || p.endsWith('/.hive/questions.md'))).toEqual([])
})

test('the band shows in the organiser session only', async ($, on) => {
  const w = world(on)
  await start($, w)
  const ui = await $.ui.mount({ ...BAND, surface: 'desktop' })
  expect((await ui.find({ type: 'Text', text: /^hive ·/ }))?.text).toBe('hive · 3 need you · T4 ready to merge')
  expect(await ui.find({ key: 'band:approve' })).toBeTruthy()
  await ui.unmount()

  // Organiser buttons submit the skills into the session.
  const pane = await $.ui.mount({ ...PANE, surface: 'desktop' })
  await pane.press({ key: 'org:merge' })
  expect(w.prompts).toEqual(['/hive:merge T4'])
  expect((await pane.find({ type: 'Text', text: /^Sent/ }))?.text).toBe("Sent /hive:merge T4: the session runs it when it's free.")
  await pane.unmount()
})

test('on Windows the main checkout is the organiser, however its path is written', async ($, on) => {
  // The session's root comes with `\\`, git and hived's answers are compared with `/`.
  const w = world(on, { root: 'D:\\code\\kiln', main: 'D:/code/kiln' })
  await start($, w)
  const ui = await $.ui.mount({ ...BAND, surface: 'desktop' })
  expect((await ui.find({ type: 'Text', text: /^hive ·/ }))?.text).toBe('hive · 3 need you · T4 ready to merge')
  await ui.unmount()
})

test('without the hive plugin the organiser buttons say so', async ($, on) => {
  const w = world(on, { skills: false })
  await start($, w)
  const pane = await $.ui.mount({ ...PANE, surface: 'desktop' })
  await pane.press({ key: 'org:merge' })
  expect(w.prompts).toEqual([])
  expect((await pane.find({ type: 'Text', text: /isn't available/ }))?.text).toBe(
    "/hive:merge T4 isn't available in this session: turn on the hive plugin here.",
  )
  await pane.unmount()
})

test('a child session in a worktree gets no band and no organiser buttons', async ($, on) => {
  const w = world(on, { root: `${ROOT}/.claude/worktrees/t3-procmon` })
  await start($, w)
  const ui = await $.ui.mount({ ...BAND, surface: 'desktop' })
  expect(await ui.find({ type: 'Text', text: /^hive ·/ })).toBeUndefined()
  await ui.unmount()
  const pane = await $.ui.mount({ ...PANE, surface: 'desktop' })
  expect(await pane.find({ key: 'approve:T4' })).toBeTruthy()
  expect(await pane.find({ key: 'org:merge' })).toBeUndefined()
  await pane.unmount()
})

test('approving with a typed note sends the approval and no move', async ($, on) => {
  const w = world(on)
  await start($, w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  const before = w.calls.filter(c => c.method === 'POST').length
  await ui.input({ key: 'note:T4', text: 'approved', kind: 'change' })
  await ui.press({ key: 'approve:T4' })
  for (let i = 0; i < 5; i++) await w.clock.settle()
  const posts = w.calls.filter(c => c.method === 'POST').slice(before)
  expect(posts.map(c => c.url)).toEqual(['/api/projects/kiln/tasks/T4/approve'])
  expect(posts[0].body).toEqual({ note: 'approved' })
  await ui.unmount()
})
