// T7 tests: answerable needs-you prompts in the panel. Break-it tests for parseContext, option
// buttons, the free-text answer, the approved merge card, separate note/back inputs, multi-line
// manual checks, and the approve-then-send-back bug (typed note, timers, every input kind).
import { expect, mock, test } from 'claude-code/testing'
import type { On } from 'claude-code'

import { parseContext } from './views'

import { fixturePath } from './testpath'

const ROOT = '/Users/me/kiln'

type Done = { text: string; done: boolean; manual: boolean }

function task(id: string, stage: string, done_when: Done[], approved = false) {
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
    approved,
  }
}

type Opts = {
  context?: string | null
  t2Text?: string
  t4Approved?: boolean
  approveMode?: 'ok' | 'conflict' | 'stale'
}

function state(o: Opts, t4Approved: boolean) {
  return {
    name: 'kiln',
    root: `${ROOT}/`,
    tasks: [
      task('T2', 'needs-you', [
        { text: 'tests pass', done: true, manual: false },
        { text: o.t2Text ?? 'Manual check: the icon shows', done: false, manual: true },
      ]),
      task('T4', 'needs-you', [], t4Approved),
    ],
    agents: [],
    needs_you: [
      { reason: 'manual-check', task: 'T2', question: null, detail: '', since: '' },
      { reason: 'answer', task: 'T3', question: 'Q1', detail: 'Q1: which?', since: '' },
      { reason: 'merge', task: 'T4', question: null, detail: 'ready to merge', since: '' },
    ],
    open_questions: [
      {
        id: 'Q1',
        text: 'NSStatusItem or MenuBarExtra?',
        task: 'T3',
        status: 'open',
        answer: null,
        raised_at: '',
        context: o.context === undefined ? 'docs/x.md\n- MenuBarExtra: simpler\n- NSStatusItem: more control' : o.context,
      },
    ],
    events: [],
  }
}

type Call = { method: string; url: string; token: string; body: unknown }

function world(on: On, o: Opts = {}) {
  const calls: Call[] = []
  let t4Approved = o.t4Approved ?? false
  const clock = mock.clock(on, { now: Date.parse('2026-12-20T10:30:00Z') })
  mock.env(on, { HOME: '/Users/me' })
  on('session.root', () => ({ value: ROOT }))
  on('session.start', (_, e) => ({ cwd: e.cwd }))
  on('process.run', () => ({ value: { exitCode: 0, stdout: '', stderr: '' } }))
  on('mcp.call', () => {
    throw new Error('no app session tools here')
  })
  on('fs.read', (_, e) => {
    const path = fixturePath(e.path)
    if (path === '/Users/me/.hive/token') return { value: 'tok1' }
    throw new Error(`ENOENT ${path}`)
  })
  on('command.register', (_, e) => ({ value: { command: e.name } }))
  on('ui.open', () => ({ value: { isPlaced: true } }))
  on('ui.status', () => ({ value: undefined }))
  on('ui.toast', () => ({ value: undefined }))
  on('ui.notify', () => ({ value: { isSent: true } }))
  on('command.list', () => ({ value: [] }) as never)
  on('command.run', () => ({ text: '' }))
  on('http.fetch', (_, e) => {
    const url = e.url.replace('http://127.0.0.1:7473', '')
    const method = e.init?.method ?? 'GET'
    const token = e.init?.headers?.['x-hive-token'] ?? ''
    const body = e.init?.body ? JSON.parse(String(e.init.body)) : undefined
    calls.push({ method, url, token, body })
    const reply = (status: number, v: unknown) => ({
      value: { status, ok: status < 300, headers: {}, text: typeof v === 'string' ? v : JSON.stringify(v) },
    })
    if (method === 'POST') {
      if (token !== 'tok1') return reply(401, { error: 'wrong X-Hive-Token' })
      if (url.endsWith('/T4/approve')) {
        if (o.approveMode === 'conflict') return reply(409, { error: 'T4 is already approved' })
        if (o.approveMode !== 'stale') t4Approved = true
        return reply(200, task('T4', 'needs-you', [], true))
      }
      return reply(200, task('T2', 'needs-you', []))
    }
    if (url === '/api/projects') return reply(200, [{ name: 'kiln', root: `${ROOT}/`, needs_you: 3 }])
    if (url === '/api/projects/kiln') return reply(200, state(o, t4Approved))
    if (url.startsWith('/api/projects/kiln/events')) return reply(200, [])
    if (url.startsWith('/api/projects/kiln/stream')) return reply(500, '')
    return reply(404, { error: 'no route' })
  })

  return { calls, clock, posts: () => calls.filter(c => c.method === 'POST') }
}

const PANE = {
  plugin: 'hive-panel',
  component: 'Pane',
  requestId: 'hive-board',
  props: { title: 'hive', isFocused: false, bodyColumns: 120, placement: 'dock', scroll: { offset: 0, bodyRows: 40 }, view: {} },
} as const

async function start($: Parameters<Parameters<typeof test>[1]>[0], w: ReturnType<typeof world>) {
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  for (let i = 0; i < 5; i++) await w.clock.settle()
}

/** Lets 4 s of wall-clock pass for the timers the panel might use, then settles. */
async function elapse(w: ReturnType<typeof world>, ms = 4000) {
  w.clock.advance(ms)
  for (let i = 0; i < 5; i++) await w.clock.settle()
}

const moves = (w: ReturnType<typeof world>) => w.posts().filter(c => c.url.endsWith('/move'))

// ---------- parseContext: pure edge cases ----------

test('parseContext: empty, null and undefined give no options and no rest', () => {
  for (const c of ['', null, undefined, '   \n  \n']) {
    expect(parseContext(c)).toEqual({ options: [], rest: '' })
  }
})

test('parseContext: only options, no rest', () => {
  expect(parseContext('- Yes: merge now\n- No: back to building')).toEqual({
    options: ['Yes: merge now', 'No: back to building'],
    rest: '',
  })
})

test('parseContext: only "- " bullets are options, "* " lines are note text', () => {
  const r = parseContext('* A\n- B')
  expect(r.options).toEqual(['B'])
  expect(r.rest).toBe('* A')
})

test('parseContext: CRLF line endings split and trim cleanly', () => {
  const r = parseContext('docs/x.md\r\n- A\r\n- B  \r\nmore note\r\n')
  expect(r.options).toEqual(['A', 'B'])
  expect(r.rest).toBe('docs/x.md\nmore note')
})

test('parseContext: option text keeps its colons, the whole line is the answer', () => {
  expect(parseContext('- MenuBarExtra: simpler: fewer lines').options).toEqual(['MenuBarExtra: simpler: fewer lines'])
})

test('parseContext: a bare dash, "--- " rules and "-x" are not options', () => {
  const r = parseContext('-\n--- \n-x\n-- y')
  expect(r.options).toEqual([])
  expect(r.rest).toBe('-\n---\n-x\n-- y')
})

test('parseContext: a bullet with only spaces is not a button', () => {
  // A "- " line with nothing after it must not become an empty or blank-labelled button.
  expect(parseContext('- \n-   \n- A').options).toEqual(['A'])
})

test('parseContext: indented bullets are options and prose lines keep order in rest', () => {
  const r = parseContext('first\n   - indented option\nlast line')
  expect(r.options).toEqual(['indented option'])
  expect(r.rest).toBe('first\nlast line')
})

test('parseContext: duplicate options are both returned (keys must not collide)', () => {
  expect(parseContext('- A\n- A').options).toEqual(['A', 'A'])
})

test('parseContext: huge input (5000 options, 1 MB of prose) stays fast and complete', () => {
  const opts = Array.from({ length: 5000 }, (_, i) => `- option ${i}`).join('\n')
  const prose = 'x'.repeat(1_000_000)
  const t0 = Date.now()
  const r = parseContext(`${prose}\n${opts}`)
  expect(r.options.length).toBe(5000)
  expect(r.options[4999]).toBe('option 4999')
  expect(r.rest.length).toBe(1_000_000)
  expect(Date.now() - t0).toBeLessThan(2000)
})

test('parseContext: a pathological line of spaces does not hang the regex', () => {
  const line = `-${' '.repeat(20000)}x`
  const t0 = Date.now()
  parseContext(line)
  expect(Date.now() - t0).toBeLessThan(2000)
})

// ---------- panel: option buttons, free text, Enter ----------

test('option buttons render per option and the free-text answer stays', async ($, on) => {
  const w = world(on)
  await start($, w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  expect(await ui.find({ key: 'opt:Q1:MenuBarExtra: simpler' })).toBeTruthy()
  expect(await ui.find({ key: 'opt:Q1:NSStatusItem: more control' })).toBeTruthy()
  expect(await ui.find({ key: 'ans:Q1' })).toBeTruthy()
  expect(await ui.find({ key: 'answer:Q1' })).toBeTruthy()
  expect((await ui.find({ type: 'Text', text: /docs\/x\.md/ }))?.text).toBe('docs/x.md')
  await ui.unmount()
})

test('pressing an option posts exactly the option text, ignoring typed free text', async ($, on) => {
  const w = world(on)
  await start($, w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  await ui.input({ key: 'ans:Q1', text: 'something else I typed', kind: 'change' })
  await ui.press({ key: 'opt:Q1:MenuBarExtra: simpler' })
  await elapse(w, 100)
  const p = w.posts().filter(c => c.url.endsWith('/questions/Q1/answer'))
  expect(p.map(c => c.body)).toEqual([{ text: 'MenuBarExtra: simpler' }])
  await ui.unmount()
})

test('free text: change then Answer posts the typed text', async ($, on) => {
  const w = world(on)
  await start($, w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  await ui.input({ key: 'ans:Q1', text: 'Both, later', kind: 'change' })
  await ui.press({ key: 'answer:Q1' })
  await elapse(w, 100)
  expect(w.posts().filter(c => c.url.endsWith('/questions/Q1/answer')).map(c => c.body)).toEqual([{ text: 'Both, later' }])
  await ui.unmount()
})

test('free text: Enter (submit) posts the typed text without a button press', async ($, on) => {
  const w = world(on)
  await start($, w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  await ui.input({ key: 'ans:Q1', text: 'typed then enter', kind: 'submit' })
  await elapse(w, 100)
  expect(w.posts().filter(c => c.url.endsWith('/questions/Q1/answer')).map(c => c.body)).toEqual([{ text: 'typed then enter' }])
  await ui.unmount()
})

test('Enter on an empty answer box must not post an empty answer', async ($, on) => {
  const w = world(on)
  await start($, w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  await ui.input({ key: 'ans:Q1', text: '', kind: 'submit' })
  await ui.input({ key: 'ans:Q1', text: '   ', kind: 'submit' })
  await elapse(w, 100)
  expect(w.posts().filter(c => c.url.endsWith('/answer'))).toEqual([])
  await ui.unmount()
})

test('a question with no context has no option buttons and still a free-text box', async ($, on) => {
  const w = world(on, { context: null })
  await start($, w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  expect(await ui.find({ key: 'opt:Q1:MenuBarExtra: simpler' })).toBeUndefined()
  expect(await ui.find({ key: 'ans:Q1' })).toBeTruthy()
  await ui.unmount()
})

test('many options (500) each get a button and the last one answers', async ($, on) => {
  const context = Array.from({ length: 500 }, (_, i) => `- choice ${i}`).join('\n')
  const w = world(on, { context })
  await start($, w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  expect(await ui.find({ key: 'opt:Q1:choice 0' })).toBeTruthy()
  expect(await ui.find({ key: 'opt:Q1:choice 499' })).toBeTruthy()
  await ui.press({ key: 'opt:Q1:choice 499' })
  await elapse(w, 100)
  expect(w.posts().at(-1)?.body).toEqual({ text: 'choice 499' })
  await ui.unmount()
})

// ---------- manual checks: numbered steps in full ----------

test('a multi-line manual check shows every numbered step in full', async ($, on) => {
  const step = '1. Run kiln. You should see the menu bar icon.\n2. Click Quit. You should see the app exit.\n3. Relaunch. You should see the icon again.'
  const w = world(on, { t2Text: `Manual check: ${step}` })
  await start($, w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  for (const line of step.split('\n')) {
    expect(await ui.find({ type: 'Text', text: line })).toBeTruthy()
  }
  expect(await ui.find({ key: 'tick:T2:2' })).toBeTruthy()
  await ui.unmount()
})

test('a manual check with CRLF line endings shows no stray carriage returns', async ($, on) => {
  const w = world(on, { t2Text: 'Manual check: 1. Run it.\r\n2. Quit.' })
  await start($, w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  expect(await ui.find({ type: 'Text', text: /\r/ })).toBeUndefined()
  expect(await ui.find({ type: 'Text', text: '2. Quit.' })).toBeTruthy()
  await ui.unmount()
})

test('a manual check tick posts the item and nothing else', async ($, on) => {
  const w = world(on, { t2Text: 'Manual check: 1. Run it.\n2. Quit.' })
  await start($, w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  await ui.press({ key: 'tick:T2:2' })
  await elapse(w, 100)
  expect(w.posts().map(c => [c.url, c.body])).toEqual([['/api/projects/kiln/tasks/T2/tick', { item: 2, done: true }]])
  await ui.unmount()
})

// ---------- merge card: approved line, separate inputs ----------

test('an approved merge shows the line and no Approve, Send back or inputs', async ($, on) => {
  const w = world(on, { t4Approved: true })
  await start($, w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  expect((await ui.find({ type: 'Text', text: 'Approved, waiting for the organiser to merge' }))?.text).toBe(
    'Approved, waiting for the organiser to merge',
  )
  expect(await ui.find({ key: 'approve:T4' })).toBeUndefined()
  expect(await ui.find({ key: 'send-back:T4' })).toBeUndefined()
  expect(await ui.find({ key: 'note:T4' })).toBeUndefined()
  expect(await ui.find({ key: 'back:T4' })).toBeUndefined()
  await ui.unmount()
})

test('an unapproved merge shows Approve, Send back and two separate inputs', async ($, on) => {
  const w = world(on)
  await start($, w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  expect(await ui.find({ key: 'approve:T4' })).toBeTruthy()
  expect(await ui.find({ key: 'send-back:T4' })).toBeTruthy()
  expect(await ui.find({ key: 'note:T4' })).toBeTruthy()
  expect(await ui.find({ key: 'back:T4' })).toBeTruthy()
  expect(await ui.find({ type: 'Text', text: 'Approved, waiting for the organiser to merge' })).toBeUndefined()
  await ui.unmount()
})

test('typing a note does not change what Send back sends (inputs are separate)', async ($, on) => {
  const w = world(on)
  await start($, w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  await ui.input({ key: 'note:T4', text: 'approved', kind: 'change' })
  await ui.press({ key: 'send-back:T4' })
  await elapse(w, 100)
  // The note is for Approve only: a Send back with an empty reason must not carry "approved".
  for (const m of moves(w)) expect((m.body as { reason: string }).reason).not.toBe('approved')
  await ui.unmount()
})

test('a Send back with no reason is allowed: the note is optional', async ($, on) => {
  const w = world(on)
  await start($, w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  await ui.press({ key: 'send-back:T4' })
  await elapse(w, 100)
  expect(moves(w).map(c => c.body)).toEqual([{ to: 'building' }])
  await ui.unmount()
})

test('a manual check card leads with Yes (ticks the item) and a quiet No (sends back, note optional)', async ($, on) => {
  const w = world(on)
  await start($, w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  expect(await ui.find({ key: 'tick:T2:2' })).toBeTruthy()
  expect(await ui.find({ key: 'send-back:T2' })).toBeTruthy()
  await ui.press({ key: 'send-back:T2' })
  await elapse(w, 100)
  expect(moves(w).map(c => [c.url, c.body])).toEqual([['/api/projects/kiln/tasks/T2/move', { to: 'building' }]])
  await ui.unmount()
})

test('duplicate option text gets distinct buttons', async ($, on) => {
  const w = world(on, { context: '- Same\n- Same' })
  await start($, w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  expect(await ui.find({ key: 'opt:Q1:Same' })).toBeTruthy()
  expect(await ui.find({ key: 'opt:Q1:Same#1' })).toBeTruthy()
  await ui.unmount()
})

test('note typed and Approve pressed in the same tick: the POST carries the note, no move follows, card shows approved', async ($, on) => {
  const w = world(on, { approveMode: 'ok' })
  await start($, w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  // No awaiting between the draft and the press.
  const typed = ui.input({ key: 'note:T4', text: 'ship it', kind: 'change' })
  const pressed = ui.press({ key: 'approve:T4' })
  await Promise.all([typed, pressed])
  for (const ms of [1000, 1000, 2000]) await elapse(w, ms)
  expect(w.posts().map(c => [c.url, c.body])).toEqual([['/api/projects/kiln/tasks/T4/approve', { note: 'ship it' }]])
  expect(moves(w)).toEqual([])
  expect(await ui.find({ type: 'Text', text: 'Approved, waiting for the organiser to merge' })).toBeTruthy()
  expect(await ui.find({ key: 'approve:T4' })).toBeUndefined()
  expect(await ui.find({ key: 'send-back:T4' })).toBeUndefined()
  expect(await ui.find({ key: 'back:T4' })).toBeUndefined()
  await ui.unmount()
})

test('Send back with a typed reason posts the move with that reason, not the note', async ($, on) => {
  const w = world(on)
  await start($, w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  await ui.input({ key: 'note:T4', text: 'approved', kind: 'change' })
  await ui.input({ key: 'back:T4', text: 'tests are flaky', kind: 'change' })
  await ui.press({ key: 'send-back:T4' })
  await elapse(w, 100)
  expect(moves(w).map(c => c.body)).toEqual([{ to: 'building', reason: 'tests are flaky' }])
  await ui.unmount()
})

test('a stale reason is not sent after the back box is cleared', async ($, on) => {
  const w = world(on)
  await start($, w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  await ui.input({ key: 'back:T4', text: 'tests are flaky', kind: 'change' })
  await ui.input({ key: 'back:T4', text: '', kind: 'change' })
  await ui.press({ key: 'send-back:T4' })
  await elapse(w, 100)
  expect(moves(w).some(c => (c.body as { reason: string }).reason === 'tests are flaky')).toBe(false)
  await ui.unmount()
})

test('Approve with a typed note sends only the approval, with the note as note', async ($, on) => {
  const w = world(on, { approveMode: 'ok' })
  await start($, w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  await ui.input({ key: 'note:T4', text: 'approved', kind: 'change' })
  await ui.press({ key: 'approve:T4' })
  await elapse(w)
  expect(w.posts().map(c => c.url)).toEqual(['/api/projects/kiln/tasks/T4/approve'])
  expect(w.posts()[0].body).toEqual({ note: 'approved' })
  await ui.unmount()
})

// The reported bug: Approve merge, then 1-4 s later a Send back with reason "approved" and an
// empty note. Each variant must end with no move posted at all.
for (const mode of ['ok', 'conflict'] as const) {
  test(`approve (${mode}) with a typed note, then 4 s of idle: no move is sent`, async ($, on) => {
    const w = world(on, { approveMode: mode })
    await start($, w)
    const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
    await ui.input({ key: 'note:T4', text: 'approved', kind: 'change' })
    await ui.press({ key: 'approve:T4' })
    await elapse(w, 1000)
    await elapse(w, 1000)
    await elapse(w, 2000)
    expect(moves(w)).toEqual([])
    await ui.unmount()
  })
}

test('after an approve succeeds the card changes to the approved line and sends nothing else', async ($, on) => {
  const w = world(on, { approveMode: 'ok' })
  await start($, w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  await ui.input({ key: 'note:T4', text: 'approved', kind: 'change' })
  await ui.press({ key: 'approve:T4' })
  await elapse(w)
  expect(await ui.find({ type: 'Text', text: 'Approved, waiting for the organiser to merge' })).toBeTruthy()
  expect(await ui.find({ key: 'send-back:T4' })).toBeUndefined()
  await elapse(w)
  expect(w.posts().map(c => c.url)).toEqual(['/api/projects/kiln/tasks/T4/approve'])
  await ui.unmount()
})

test('approve (conflict, card stays), then typing in both inputs by change and submit sends no move', async ($, on) => {
  const w = world(on, { approveMode: 'conflict' })
  await start($, w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  await ui.input({ key: 'note:T4', text: 'approved', kind: 'change' })
  await ui.press({ key: 'approve:T4' })
  await elapse(w)
  for (const kind of ['change', 'submit'] as const) {
    await ui.input({ key: 'note:T4', text: `approved ${kind}`, kind })
    await ui.input({ key: 'back:T4', text: 'approved', kind })
    await elapse(w, 1000)
  }
  await elapse(w, 4000)
  expect(moves(w)).toEqual([])
  await ui.unmount()
})

test('a conflict on Approve leaves the card in place and sends no move', async ($, on) => {
  const w = world(on, { approveMode: 'conflict' })
  await start($, w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  await ui.press({ key: 'approve:T4' })
  await elapse(w)
  expect(await ui.find({ key: 'send-back:T4' })).toBeTruthy()
  expect(moves(w)).toEqual([])
  await ui.unmount()
})

test('a note typed in the pane is not sent by /hive-approve T4 without a note', async ($, on) => {
  const w = world(on, { approveMode: 'ok' })
  await start($, w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  await ui.input({ key: 'note:T4', text: 'private draft', kind: 'change' })
  await $.command.run({ command: 'hive-approve', args: 'T4' })
  await elapse(w, 100)
  expect(w.posts().map(c => [c.url, c.body])).toEqual([['/api/projects/kiln/tasks/T4/approve', {}]])
  await ui.unmount()
})

test('/hive-approve T4 with a note sends that note', async ($, on) => {
  const w = world(on, { approveMode: 'ok' })
  await start($, w)
  await $.command.run({ command: 'hive-approve', args: 'T4 looks good' })
  await elapse(w, 100)
  expect(w.posts().map(c => c.body)).toEqual([{ note: 'looks good' }])
})

test('Send back is hidden once Approve has succeeded, even while the card still shows unapproved', async ($, on) => {
  const w = world(on, { approveMode: 'stale' })
  await start($, w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  expect(await ui.find({ key: 'send-back:T4' })).toBeTruthy()
  await ui.press({ key: 'approve:T4' })
  await elapse(w, 100)
  expect(w.posts().map(c => c.url)).toEqual(['/api/projects/kiln/tasks/T4/approve'])
  expect(await ui.find({ key: 'send-back:T4' })).toBeUndefined()
  expect(await ui.find({ key: 'back:T4' })).toBeUndefined()
  await ui.unmount()
})

test('after a successful Approve the note and reason boxes are cleared, so a stale note is not re-sent', async ($, on) => {
  const w = world(on, { approveMode: 'stale' })
  await start($, w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  await ui.input({ key: 'back:T4', text: 'old reason', kind: 'change' })
  await ui.input({ key: 'note:T4', text: 'old note', kind: 'change' })
  await ui.press({ key: 'approve:T4' })
  await elapse(w, 100)
  expect(w.posts().map(c => c.body)).toEqual([{ note: 'old note' }])
  // The pane's own Approve pressed again reads its (now empty) box.
  await ui.press({ key: 'approve:T4' })
  await elapse(w, 100)
  expect(w.posts().map(c => c.body)).toEqual([{ note: 'old note' }, {}])
  await ui.unmount()
})
