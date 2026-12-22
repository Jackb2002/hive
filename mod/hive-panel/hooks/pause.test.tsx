// T14: the pause switch in the panel: a Pause button posts /pause, the pane then says Paused and
// offers Resume, which posts /resume. The write routes need the token.
import { expect, mock, test } from 'claude-code/testing'
import type { On } from 'claude-code'

import { fixturePath } from './testpath'

const ROOT = '/Users/me/kiln'

function world(on: On) {
  const calls: { method: string; url: string; token: string; body: unknown }[] = []
  let paused: { since: string; by: string } | null = null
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
      if (url === '/api/projects/kiln/pause') {
        paused = { since: '2026-12-20T10:30:00Z', by: 'panel' }
        return reply(200, { paused })
      }
      if (url === '/api/projects/kiln/resume') {
        paused = null
        return reply(200, { paused: null })
      }
      return reply(404, { error: 'no route' })
    }
    if (url === '/api/projects') return reply(200, [{ name: 'kiln', root: `${ROOT}/`, needs_you: 0 }])
    if (url === '/api/projects/kiln')
      return reply(200, { name: 'kiln', root: `${ROOT}/`, tasks: [], agents: [], needs_you: [], open_questions: [], events: [], paused })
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

async function settle(w: ReturnType<typeof world>) {
  for (let i = 0; i < 5; i++) await w.clock.settle()
}

test('Pause posts /pause with the token, the pane says Paused and offers Resume, which posts /resume', async ($, on) => {
  const w = world(on)
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await settle(w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  expect(await ui.find({ key: 'resume' })).toBeFalsy()
  await ui.press({ key: 'pause' })
  await settle(w)
  expect(w.posts().map(c => [c.url, c.token, c.body])).toEqual([['/api/projects/kiln/pause', 'tok1', { by: 'panel' }]])
  expect(await ui.find({ type: 'Text', text: /Paused since 2026-12-20 10:30/ })).toBeTruthy()
  expect(await ui.find({ key: 'pause' })).toBeFalsy()
  await ui.press({ key: 'resume' })
  await settle(w)
  expect(w.posts().map(c => c.url)).toEqual(['/api/projects/kiln/pause', '/api/projects/kiln/resume'])
  expect(await ui.find({ type: 'Text', text: /Paused since/ })).toBeFalsy()
  expect(await ui.find({ key: 'pause' })).toBeTruthy()
  await ui.unmount()
})
