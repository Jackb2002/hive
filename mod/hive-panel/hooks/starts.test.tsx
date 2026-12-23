// T26: a start request opens nothing by itself; the person's press on Start does, through the
// organiser's turn, and what the app answers shows on the card. The app's session tool is faked.
import { expect, mock, test } from 'claude-code/testing'
import type { On } from 'claude-code'

import { waitingLine } from './deliver'
import { refusal } from './starts'
import { fixturePath } from './testpath'

const ROOT = '/Users/me/kiln'
const ASKED = '2026-12-20T10:20:00Z'
const PANE = {
  plugin: 'hive-panel',
  component: 'Pane',
  requestId: 'hive-board',
  surface: 'desktop',
  props: { title: 'hive', isFocused: false, bodyColumns: 120, placement: 'dock', scroll: { offset: 0, bodyRows: 40 }, view: {} },
} as const
const BAND = { plugin: 'hive-panel', component: 'AbovePrompt', surface: 'desktop', props: { hasSurvey: false } } as const

const task = (id: string, over: object = {}) => ({
  id, title: `title ${id}`, stage: 'planned', depends: [], owner: null, files: [], spec: '', done_when: [], role: null,
  ready: true, claim: null, stage_since: '2026-12-20T10:00:00Z', blocked_reason: null, start_requested: null, ...over,
})
const request = (event: number, id: string) => ({
  event, kind: 'start.requested', task: id, to: { organiser: true },
  text: `The person asked to start ${id}: run \`/hive:organise start ${id}\`.`, since: ASKED, gone: false,
})

type Opts = { root?: string; tasks?: object[]; paused?: object; skills?: boolean; drop?: string; app?: () => object }

function world(on: On, o: Opts = {}) {
  const w = {
    prompts: [] as string[],
    takes: [] as string[],
    returned: [] as string[],
    /** Each call the panel itself made to an app tool. */
    mcp: [] as string[],
    tasks: o.tasks ?? [task('T3', { start_requested: ASKED }), task('T5')],
    clock: mock.clock(on, { now: Date.parse('2026-12-20T10:30:00Z') }),
  }
  mock.env(on, { HOME: '/Users/me' })
  on('session.root', () => ({ value: o.root ?? ROOT }))
  on('session.id', () => ({ value: 's-organiser' }))
  on('session.start', (_, e) => ({ cwd: e.cwd }))
  on('process.run', () => ({ value: { exitCode: 0, stdout: `${ROOT}/.git\n`, stderr: '' } }))
  on('mcp.call', (_, e) => {
    w.mcp.push(e.tool)
    throw new Error('no app session tools here')
  })
  on('fs.read', (_, e) => {
    if (fixturePath(e.path) === '/Users/me/.hive/token') return { value: 'tok1' }
    throw new Error('ENOENT')
  })
  on('command.register', (_, e) => ({ value: { command: e.name } }))
  on('command.list', () => ({ value: o.skills === false ? [] : [{ name: 'hive:organise', description: '' }] }) as never)
  on('ui.open', () => ({ value: { isPlaced: true } }))
  on('ui.status', () => ({ value: undefined }))
  on('ui.toast', () => ({ value: undefined }))
  on('ui.notify', () => ({ value: { isSent: true } }))
  on('prompt.submit', (_, e) => {
    w.prompts.push(e.text)
    return o.drop ? { drop: o.drop } : { text: e.text }
  })
  on('tool.call', () => (o.app?.() ?? { result: 'ok', text: 'ok' }) as never)
  on('http.fetch', (_, e) => {
    const url = e.url.replace('http://127.0.0.1:7473', '')
    const reply = (status: number, v: unknown) => ({ value: { status, ok: status < 400, headers: {}, text: JSON.stringify(v) } })
    const m = /\/deliveries\/(\d+)$/.exec(url)
    if (m) {
      w.takes.push(m[1])
      return reply(200, {})
    }
    const back = /\/deliveries\/(\d+)\/return$/.exec(url)
    if (back) {
      w.returned.push(back[1])
      w.takes = w.takes.filter(t => t !== back[1])
      return reply(200, {})
    }
    if (url === '/api/projects') return reply(200, [{ name: 'kiln', root: `${ROOT}/`, needs_you: 0 }])
    if (url === '/api/projects/kiln') {
      return reply(200, { name: 'kiln', root: `${ROOT}/`, tasks: w.tasks, agents: [], needs_you: [], open_questions: [], events: [], paused: o.paused ?? null })
    }
    if (url === '/api/projects/kiln/deliveries') {
      return reply(200, [request(10, 'T3')].filter(d => !w.takes.includes(String(d.event))))
    }
    return reply(500, '')
  })

  return w
}

type Engine = Parameters<Parameters<typeof test>[1]>[0]

async function start($: Engine, w: ReturnType<typeof world>) {
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  for (let i = 0; i < 8; i++) await w.clock.settle()
}

/** The organiser's model asks the app for the child's session. */
async function modelStarts($: Engine, w: ReturnType<typeof world>, over: object = {}) {
  await $.tool.call({ tool: 'mcp__ccd_session__start_session', title: 'Kiln : T3 Hotkeys', initiation: 'user_asked', ...over } as never)
  for (let i = 0; i < 4; i++) await w.clock.settle()
}

test('a request alone submits nothing, takes nothing and calls no app tool to start one', async ($, on) => {
  const w = world(on)
  await start($, w)
  expect(w.prompts).toEqual([])
  expect(w.takes).toEqual([])
  expect(w.mcp).not.toContain('start_session')
  const ui = await $.ui.mount(PANE)
  expect((await ui.find({ key: 'start:T3' }))?.text).toBe('Start T3')
  // Only the task that was asked for has the button.
  expect(await ui.find({ key: 'start:T5' })).toBeUndefined()
  await ui.unmount()
})

test('one press on the card asks the organiser to start it, once, and the request is taken', async ($, on) => {
  const w = world(on)
  await start($, w)
  const ui = await $.ui.mount(PANE)
  await ui.press({ key: 'start:T3' })
  expect(w.prompts).toEqual(['The person pressed Start for T3 in the hive panel: run `/hive:organise start T3` now.'])
  expect(w.takes).toEqual(['10'])
  expect((await ui.find({ type: 'Text', text: /^Asked/ }))?.text).toBe("Asked this session to start T3: it does when it's free")
  expect((await ui.find({ key: 'start:T3' }))?.text).toBe('Start T3 again')
  await ui.unmount()
})

test('the band has the press too, and drops it once sent', async ($, on) => {
  const w = world(on)
  await start($, w)
  const ui = await $.ui.mount(BAND)
  expect((await ui.find({ type: 'Text', text: /^hive ·/ }))?.text).toBe('hive · ▶ T3 start requested')
  await ui.press({ key: 'band:start' })
  expect(w.prompts.length).toBe(1)
  expect(await ui.find({ key: 'band:start' })).toBeUndefined()
  await ui.unmount()
})

test('Start ready goes the same way, for every ready task', async ($, on) => {
  const w = world(on)
  await start($, w)
  const ui = await $.ui.mount(PANE)
  await ui.press({ key: 'org:start' })
  expect(w.prompts).toEqual(['The person pressed Start for T3 T5 in the hive panel: run `/hive:organise start T3 T5` now.'])
  await ui.unmount()
})

test('a start the app refuses shows its reason on the card, and can be pressed again', async ($, on) => {
  const why = 'Not started: the user did not ask for this on this turn.'
  const w = world(on, { app: () => ({ result: why, text: why, isError: true }) })
  await start($, w)
  const ui = await $.ui.mount(PANE)
  await ui.press({ key: 'start:T3' })
  await modelStarts($, w)
  expect((await ui.find({ type: 'Text', text: /did not ask/ }))?.text).toBe(`Not started: ${why}`)
  // The card left to click afterwards doesn't hide the reason.
  await modelStarts($, w, { initiation: 'own_initiative' })
  expect(await ui.find({ type: 'Text', text: /did not ask/ })).toBeTruthy()
  await ui.press({ key: 'start:T3' })
  expect(w.prompts.length).toBe(2)
  await ui.unmount()
})

test("an opened session says so, and the child's claim clears the row", async ($, on) => {
  const w = world(on, { app: () => ({ result: 'x', text: 'Started session "Kiln : T3 Hotkeys" (session_id: local_ab12-cd34, name: t3). It runs on its own.' }) })
  await start($, w)
  await modelStarts($, w)
  const ui = await $.ui.mount(PANE)
  expect((await ui.find({ type: 'Text', text: /^Session/ }))?.text).toBe('Session opened')
  w.tasks = [task('T3', { stage: 'building', ready: false, claim: { agent: 'implementer', level: 'senior', branch: 't3', session: 's', since: '' } })]
  await w.clock.advance(4000)
  for (let i = 0; i < 8; i++) await w.clock.settle()
  expect(await ui.find({ key: 'start:T3' })).toBeUndefined()
  expect(await ui.find({ type: 'Text', text: /^Session/ })).toBeUndefined()
  await ui.unmount()
})

test('while paused there is no Start to press, and no line left behind', async ($, on) => {
  const w = world(on, { paused: { since: ASKED, by: 'you' } })
  await start($, w)
  const ui = await $.ui.mount(PANE)
  expect(await ui.find({ key: 'start:T3' })).toBeUndefined()
  expect((await ui.find({ key: 'org:start' }))?.text).toBe('Paused')
  await ui.press({ key: 'org:start' })
  expect(w.prompts).toEqual([])
  expect(w.takes).toEqual([])
  expect(await ui.find({ type: 'Text', text: /^Paused since/ })).toBeTruthy()
  await ui.unmount()
})

test('a prompt that did not go in leaves the request waiting', async ($, on) => {
  const w = world(on, { drop: 'a hook said no' })
  await start($, w)
  const ui = await $.ui.mount(PANE)
  await ui.press({ key: 'start:T3' })
  // Taken, then given back.
  expect(w.returned).toEqual(['10'])
  expect(w.takes).toEqual([])
  expect((await ui.find({ type: 'Text', text: /a hook said no/ }))?.text).toBe("/hive:organise start T3 didn't run: a hook said no")
  await ui.unmount()
})

test('without the hive plugin the press says so', async ($, on) => {
  const w = world(on, { skills: false })
  await start($, w)
  const ui = await $.ui.mount(PANE)
  await ui.press({ key: 'start:T3' })
  expect(w.prompts).toEqual([])
  expect(await ui.find({ type: 'Text', text: /isn't available/ })).toBeTruthy()
  await ui.unmount()
})

test("a child's session shows where to press, with no button", async ($, on) => {
  const w = world(on, { root: `${ROOT}/.claude/worktrees/t9` })
  await start($, w)
  const ui = await $.ui.mount(PANE)
  expect(await ui.find({ key: 'start:T3' })).toBeUndefined()
  expect(await ui.find({ type: 'Text', text: /^press Start in the organiser/ })).toBeTruthy()
  await ui.unmount()
})

test('pure: only an answer naming a new session counts as opened', () => {
  expect(refusal({ text: 'Started session "Kiln : T3 Hotkeys" (session_id: local_1f92-ab, name: t3).' })).toBe(null)
  expect(refusal({ text: 'The app will not start one now.\nMore.' })).toBe('The app will not start one now. More.')
  expect(refusal({ text: 'local_1f92 is busy', isError: true })).toBe('local_1f92 is busy')
  expect(refusal({ deny: 'blocked' })).toBe('blocked')
  expect(refusal({})).toBe('the app gave no reason')
  expect(waitingLine(request(1, 'T3') as never)).toBe("press Start in the organiser session's hive panel")
})
