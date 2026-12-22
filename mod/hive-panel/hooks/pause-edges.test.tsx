// T14 edge cases for the pause switch in the panel: a refused token, a missing route, a network
// failure, and a resume that fails all leave the pane as it was and say why. A snapshot with a
// garbage marker, or from an older hived with no `paused` field, renders without a broken line.
// The happy path is in pause.test.tsx.
import { expect, mock, test } from 'claude-code/testing'
import type { On } from 'claude-code'

import { fixturePath } from './testpath'

const ROOT = '/Users/me/kiln'

type Reply = { status: number; body: unknown } | 'throw'

function world(
  on: On,
  o: {
    paused?: { since: string; by: string } | null | 'absent'
    pauseReply?: Reply
    resumeReply?: Reply
  },
) {
  const calls: { method: string; url: string; token: string }[] = []
  let paused: { since: string; by: string } | null =
    o.paused === 'absent' || o.paused === undefined || o.paused === null ? null : o.paused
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
    calls.push({ method, url, token })
    const reply = (r: Reply) => {
      if (r === 'throw') throw new Error('socket hang up')
      return { value: { status: r.status, ok: r.status < 300, headers: {}, text: JSON.stringify(r.body) } }
    }
    if (method === 'POST' && url === '/api/projects/kiln/pause') {
      if (o.pauseReply) return reply(o.pauseReply)
      paused = { since: '2026-12-20T10:30:00Z', by: 'panel' }
      return reply({ status: 200, body: { paused } })
    }
    if (method === 'POST' && url === '/api/projects/kiln/resume') {
      if (o.resumeReply) return reply(o.resumeReply)
      paused = null
      return reply({ status: 200, body: { paused: null } })
    }
    if (method === 'POST') return reply({ status: 404, body: { error: 'no route' } })
    if (url === '/api/projects') return reply({ status: 200, body: [{ name: 'kiln', root: `${ROOT}/`, needs_you: 0 }] })
    if (url === '/api/projects/kiln') {
      const state: Record<string, unknown> = { name: 'kiln', root: `${ROOT}/`, tasks: [], agents: [], needs_you: [], open_questions: [], events: [] }
      if (o.paused !== 'absent') state.paused = paused
      return reply({ status: 200, body: state })
    }
    if (url.startsWith('/api/projects/kiln/events')) return reply({ status: 200, body: [] })
    if (url.startsWith('/api/projects/kiln/stream')) return reply({ status: 500, body: '' })
    return reply({ status: 404, body: { error: 'no route' } })
  })

  return { calls, clock, posts: (route: string) => calls.filter(c => c.method === 'POST' && c.url.endsWith(route)).length }
}

const PANE = {
  plugin: 'hive-panel',
  component: 'Pane',
  requestId: 'hive-board',
  props: { title: 'hive', isFocused: false, bodyColumns: 120, placement: 'dock', scroll: { offset: 0, bodyRows: 40 }, view: {} },
} as const

async function settle(w: ReturnType<typeof world>) {
  for (let i = 0; i < 5; i++) await w.clock.settle()
}

test('a refused token on Pause shows the error and leaves the pane saying not paused', async ($, on) => {
  const w = world(on, { pauseReply: { status: 401, body: { error: 'wrong X-Hive-Token' } } })
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await settle(w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  await ui.press({ key: 'pause' })
  await settle(w)
  expect(await ui.find({ type: 'Text', text: /token refused/ })).toBeTruthy()
  expect(await ui.find({ type: 'Text', text: /Paused since/ })).toBeFalsy()
  expect(await ui.find({ key: 'pause' })).toBeTruthy()
  expect(await ui.find({ key: 'resume' })).toBeFalsy()
  await ui.unmount()
})

test('a 404 on Pause (no such route, an older hived) shows hived\'s message and does not flip', async ($, on) => {
  const w = world(on, { pauseReply: { status: 404, body: { error: 'no route' } } })
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await settle(w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  await ui.press({ key: 'pause' })
  await settle(w)
  expect(await ui.find({ type: 'Text', text: /no route/ })).toBeTruthy()
  expect(await ui.find({ type: 'Text', text: /Paused since/ })).toBeFalsy()
  expect(await ui.find({ key: 'pause' })).toBeTruthy()
  await ui.unmount()
})

test('a network failure on Pause says hived is not running and does not flip', async ($, on) => {
  const w = world(on, { pauseReply: 'throw' })
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await settle(w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  await ui.press({ key: 'pause' })
  await settle(w)
  expect(await ui.find({ type: 'Text', text: /hived not running|hang up/ })).toBeTruthy()
  expect(await ui.find({ type: 'Text', text: /Paused since/ })).toBeFalsy()
  expect(await ui.find({ key: 'pause' })).toBeTruthy()
  await ui.unmount()
})

test('a refused token on Resume keeps the pane saying Paused, with Resume offered', async ($, on) => {
  const w = world(on, {
    paused: { since: '2026-12-20T10:30:00Z', by: 'panel' },
    resumeReply: { status: 401, body: { error: 'wrong X-Hive-Token' } },
  })
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await settle(w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  expect(await ui.find({ type: 'Text', text: /Paused since 2026-12-20 10:30/ })).toBeTruthy()
  await ui.press({ key: 'resume' })
  await settle(w)
  expect(await ui.find({ type: 'Text', text: /token refused/ })).toBeTruthy()
  expect(await ui.find({ type: 'Text', text: /Paused since 2026-12-20 10:30/ })).toBeTruthy()
  expect(await ui.find({ key: 'resume' })).toBeTruthy()
  expect(await ui.find({ key: 'pause' })).toBeFalsy()
  await ui.unmount()
})

test('a 401 is tried once more with a fresh token before the error shows', async ($, on) => {
  const w = world(on, { pauseReply: { status: 401, body: { error: 'wrong X-Hive-Token' } } })
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await settle(w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  await ui.press({ key: 'pause' })
  await settle(w)
  expect(w.posts('/pause')).toBe(2)
  await ui.unmount()
})

test('an older hived with no paused field shows Pause and no paused line', async ($, on) => {
  const w = world(on, { paused: 'absent' })
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await settle(w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  expect(await ui.find({ type: 'Text', text: /Paused/ })).toBeFalsy()
  expect(await ui.find({ key: 'pause' })).toBeTruthy()
  await ui.unmount()
})

test('a garbage marker (since empty) renders a readable paused line, not "since :"', async ($, on) => {
  const w = world(on, { paused: { since: '', by: 'unknown' } })
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await settle(w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  expect(await ui.find({ type: 'Text', text: /Paused since :/ })).toBeFalsy()
  expect(await ui.find({ type: 'Text', text: /gates skip/ })).toBeTruthy()
  expect(await ui.find({ key: 'resume' })).toBeTruthy()
  await ui.unmount()
})
