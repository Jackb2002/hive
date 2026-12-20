// R0 evidence only: the probe mod as run (paths are the research session's scratch folder). Not for install.
// Throwaway R0 probe. Read-only against hived (GETs only). Writes findings to the scratchpad.
import type { EngineInterface, Register } from 'claude-code'

const OUT = '/private/tmp/claude-502/s/790862712255/scratchpad/probe.json'
const BASE = 'http://127.0.0.1:7473'
const PANE = 'hive-probe'
const found: Record<string, unknown> = {}
let presses = 0
let lastInput = ''

async function save($: EngineInterface) {
  await $.fs.write(OUT, JSON.stringify(found, null, 2))
}
async function probe($: EngineInterface, name: string, f: () => Promise<unknown>) {
  const t0 = Date.now()
  try {
    found[name] = { ok: true, ms: Date.now() - t0, value: await f() }
  } catch (err) {
    found[name] = { ok: false, ms: Date.now() - t0, error: String(err).slice(0, 400) }
  }
  await save($)
}

async function runAll($: EngineInterface) {
  found.startedAt = new Date().toISOString()
  await probe($, 'session.id', () => $.session.id())
  await probe($, 'session.root', () => $.session.root())
  await probe($, 'session.cwd', () => $.session.cwd())
  await probe($, 'session.surfaces', () => $.session.surfaces())
  await probe($, 'session.version', () => $.session.version())
  await probe($, 'session.info', async () => {
    const i = await $.session.info()
    return { platform: i.platform, isHosted: i.isHosted, state: i.state }
  })
  await probe($, 'http.get.projects', async () => {
    const r = await $.http.fetch(`${BASE}/api/projects`, { timeoutMs: 3000 })
    return { status: r.status, bytes: r.text.length, head: r.text.slice(0, 120) }
  })
  await probe($, 'http.get.root.meta', async () => {
    const r = await $.http.fetch(`${BASE}/`, { timeoutMs: 3000 })
    return { status: r.status, hasMetaToken: r.text.includes('hive-token') }
  })
  await probe($, 'http.get.badHost', async () => {
    const r = await $.http.fetch(`${BASE}/api/projects`, { timeoutMs: 3000, headers: { Host: 'evil.example' } } as never)
    return { status: r.status }
  })
  await probe($, 'fs.read.tokenLike', async () => {
    const t = await $.fs.read('/private/tmp/claude-502/s/790862712255/scratchpad/fake-token')
    return { length: t.trim().length }
  })
  await probe($, 'fs.list.home.hive', async () => (await $.fs.list('/Users/jackpersonal/.hive')).map(e => e.name))
  await probe($, 'mcp.list_sessions', async () => {
    const r = await $.mcp.call('ccd_session_mgmt', 'list_sessions', { linked: true })
    return JSON.stringify(r).slice(0, 600)
  })
  await probe($, 'mcp.get_session', async () => {
    const r = await $.mcp.call('ccd_session_mgmt', 'get_session', {})
    return JSON.stringify(r).slice(0, 600)
  })
  await probe($, 'tool.list.mcpServers', async () => {
    const tools = await $.tool.list()
    const servers = new Set<string>()
    for (const t of tools) {
      const n = String((t as { name?: string }).name ?? '')
      if (n.startsWith('mcp__')) servers.add(n.split('__')[1])
    }
    return [...servers]
  })
  await probe($, 'clock.every.100ms.for2s', async () => {
    let n = 0
    const tick = $.clock.every(100, () => { n++ })
    await $.clock.sleep(2000)
    tick.cancel()
    return { ticks: n }
  })
  await probe($, 'http.stream.sse.8s', async () => {
    let chunks = 0, bytes = 0, first = ''
    const feed = $.http.stream(`${BASE}/api/projects/kiln/stream`, { timeoutMs: 8000 })
    try {
      for await (const c of feed) {
        const text = ('text' in c ? c.text : '') ?? ''
        chunks++; bytes += text.length
        if (!first) first = text.slice(0, 200)
      }
    } catch (err) {
      return { chunks, bytes, first, endedWith: String(err).slice(0, 200) }
    }
    return { chunks, bytes, first, endedWith: 'closed' }
  })
  found.doneAt = new Date().toISOString()
  await save($)
}

export const register: Register = on => {
  on('session.start', async ($, e, next) => {
    const started = await next(e)
    await $.command.register({ name: 'hive-probe', description: 'R0 probe pane (throwaway)' })
    $.ui.status('hive-probe · loaded')
    void runAll($).then(() => {
      $.ui.toast('hive-probe: done')
      $.ui.status('hive-probe · done')
    })
    void $.ui.open({ id: PANE, title: 'probe' })
    return started
  })

  on('command.run', { command: 'hive-probe' }, async $ => {
    const { isPlaced } = await $.ui.open({ id: PANE, title: 'probe' })
    return { text: `probe pane placed: ${isPlaced}` }
  })

  on('ui.render', { component: 'Pane', requestId: PANE }, async ($, e) => {
    const { Box, Text, Button, Input, Link } = $.ui.resolve(e)
    found.lastRender = { surface: e.surface, cols: e.props.bodyColumns, at: Date.now() }
    return (
      <Box flexDirection="column" gap={1}>
        <Text bold>hive probe (throwaway)</Text>
        <Text>surface {e.surface} · presses {presses} · input "{lastInput}"</Text>
        <Box flexDirection="row" gap={1}>
          <Button key="press" label="Press me" onPress={async () => {
            presses++
            found.press = { presses, at: new Date().toISOString() }
            await save($)
            await $.ui.invalidate('ui.render')
          }} />
        </Box>
        <Input key="note" placeholder="type and Enter" onInput={async (value: string, ev) => {
          if (ev.kind !== 'submit') return
          lastInput = value
          found.input = { value, at: new Date().toISOString() }
          await save($)
          await $.ui.invalidate('ui.render')
        }} />
        <Link href="http://127.0.0.1:7473/" label="dashboard (http link)" />
      </Box>
    )
  })
}
