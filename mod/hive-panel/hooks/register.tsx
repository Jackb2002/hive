// hive-panel: hive's control surface beside the chat, live from hived.
// Design: hive/docs/components/panel-mod.md. Hooks only; logic lives in the other modules.
import { atom, read, update } from 'claude-code'
import type { EngineInterface, Register } from 'claude-code'

import { back, openTask, parseCommand, run, runSkill, setDraft } from './actions'
import type { Action } from './actions'
import { baseUrl, browserCommand, forgetToken } from './api'
import { kickLive, startLive, splitNeeds } from './live'
import { noteStart, startKey, startLine, startTasks } from './starts'
import type { StartAnswer } from './starts'
import { BOARD_VIEW, EMPTY_LIVE, NO_CONNECT, NO_DRAFTS, NO_PENDING } from './values'
import { bandText, boardView, offlineView, startRequested, taskView } from './views'
import type { Handlers, UI } from './views'

const live = atom({ plugin: 'hive-panel', key: 'live' } as const, EMPTY_LIVE, { shape: 'live-1' })
const view = atom({ plugin: 'hive-panel', key: 'view' } as const, BOARD_VIEW, { shape: 'view-1' })
const pending = atom({ plugin: 'hive-panel', key: 'pending' } as const, NO_PENDING, { shape: 'pending-1' })
const drafts = atom({ plugin: 'hive-panel', key: 'drafts' } as const, NO_DRAFTS, { shape: 'drafts-1' })
const connect = atom({ plugin: 'hive-panel', key: 'connect' } as const, NO_CONNECT, { shape: 'connect-2' })

const PANE = 'hive-board'
const TITLE = 'hive'

const COMMANDS: { name: string; description: string }[] = [
  { name: 'hive-board', description: "Show this project's hive board in a pane" },
  { name: 'hive-approve', description: 'Approve a task for merge: /hive-approve T4 [note]' },
  { name: 'hive-answer', description: 'Answer an open question: /hive-answer Q3 <text>' },
  { name: 'hive-tick', description: "Tick a task's done-when item: /hive-tick T4 2" },
  { name: 'hive-dashboard', description: "Open hived's dashboard in the browser" },
  { name: 'hive-connect', description: 'Point this session at another hived: /hive-connect <port> [token file] [project] | default' },
  { name: 'hive-band', description: 'Band, toasts and organiser buttons here: /hive-band on | off | auto' },
]

async function openPane($: EngineInterface): Promise<boolean> {
  return (await $.ui.open({ id: PANE, title: TITLE })).isPlaced
}

/** Opens the pane by itself where there is something to show: hived's board for this project. */
async function openIfBoard($: EngineInterface): Promise<void> {
  if ((await read($, live)).state) await openPane($)
}

function handlers($: EngineInterface): Handlers {
  return {
    act: (a: Action) => void run($, a, { draft: true }).catch(() => undefined),
    draft: (key, value) => void setDraft($, key, value).catch(() => undefined),
    open: id => void openTask($, id).catch(() => undefined),
    back: () => void back($).catch(() => undefined),
    // The skills run as if the person typed them: the organiser's model does the work.
    mergeNext: id => void runSkill($, 'hive:merge', id ?? '').catch(() => undefined),
    start: (ids, onCard) => startTasks($, ids, onCard).catch(() => undefined),
    dashboard: () => void openDashboard($).catch(() => undefined),
  }
}

async function openDashboard($: EngineInterface): Promise<string> {
  // The app draws only https links, so the browser opens it.
  const url = await baseUrl($)
  const os = await $.env.get('OS')
  try {
    const kernel = os === 'Windows_NT' ? '' : (await $.process.run(['uname', '-s'], { timeoutMs: 3000 })).stdout.trim()
    const r = await $.process.run(browserCommand(os, kernel, url), { timeoutMs: 5000 })

    return r.exitCode === 0 ? `Opened ${url}` : `Couldn't open ${url}: ${r.stderr.trim()}`
  } catch (err) {
    // No such program (a Linux without xdg-open): the address is what matters.
    return `Couldn't open ${url}: ${String(err)}`
  }
}

export const register: Register = on => {
  on('session.start', async ($, e, next) => {
    const started = await next(e)
    for (const c of COMMANDS) await $.command.register(c)
    startLive($)
    // The app attaches its surface later (when the session is viewed), so try both now and then.
    void $.clock
      .sleep(1500)
      .then(() => openIfBoard($))
      .catch(() => undefined)

    return started
  })

  on('session.attach', async ($, e, next) => {
    const r = await next(e)
    void openIfBoard($).catch(() => undefined)

    return r
  })

  on('command.run', { command: 'hive-board' }, async $ => {
    startLive($)
    const r = await $.ui.open({ id: PANE, title: TITLE })
    if (r.isPlaced) return { text: 'hive board opened.' }
    // Most often the app hasn't attached to this session yet: a second try works.
    const why = 'reason' in r && typeof r.reason === 'string' ? r.reason : ''

    return {
      text: why.startsWith('no-surface')
        ? 'The app is still attaching to this session: run /hive-board again.'
        : `No pane here${why ? ` (${why})` : ''}.`,
    }
  })

  on('command.run', { command: 'hive-dashboard' }, async $ => ({ text: await openDashboard($) }))

  on('command.run', { command: 'hive-connect' }, async ($, e) => {
    const [port = '', file = '', project = ''] = e.args.trim().split(/\s+/)
    if (port === 'default' || port === '') {
      await update($, connect, c => ({ ...c, port: 0, tokenFile: '', project: '' }))
    } else {
      const n = Number(port)
      if (!Number.isInteger(n) || n < 1 || n > 65535) {
        return { text: 'Usage: /hive-connect <port> [token file] [project] | default' }
      }
      await update($, connect, c => ({ ...c, port: n, tokenFile: file === '-' ? '' : file, project }))
    }
    forgetToken()
    await update($, live, l => ({ ...l, mode: 'starting', project: '', state: null, lastEvent: 0 }))
    kickLive()

    return { text: `hive panel now uses ${await baseUrl($)}.` }
  })

  on('command.run', { command: 'hive-band' }, async ($, e) => {
    const v = e.args.trim()
    if (v !== 'on' && v !== 'off' && v !== 'auto') return { text: 'Usage: /hive-band on | off | auto' }
    await update($, connect, c => ({ ...c, organiser: v }))
    // The loop works out the organiser again on its next round.
    await update($, live, l => ({ ...l, project: '', main: '' }))
    kickLive()

    return { text: `hive band ${v === 'auto' ? 'follows the session title and folder' : v}.` }
  })

  for (const name of ['hive-approve', 'hive-answer', 'hive-tick']) {
    on('command.run', { command: name }, async ($, e) => {
      const a = parseCommand(name, e.args)
      if (typeof a === 'string') return { text: a }
      const r = await run($, a)

      return { text: r.text }
    })
  }

  on('ui.render', { component: 'Pane', requestId: PANE }, async ($, e) => {
    const ui = $.ui.resolve(e) as UI
    const lv = await read($, live)
    const wide = (e.props.bodyColumns ?? 40) >= 90
    const h = handlers($)
    if (!lv.state || lv.mode === 'offline' || lv.mode === 'no-project') {
      return offlineView(ui, lv)
    }
    const now = await $.clock.now()
    const v = await read($, view)
    const p = await read($, pending)
    if (v.screen === 'task') return taskView(ui, lv.state, v.id, v.events, p, now, h)

    return boardView(ui, lv, p, await read($, drafts), wide, now, h)
  })

  // The app's answer to a child's start goes on its card. Only watches: the result is untouched. A
  // session card to click (`own_initiative`) is no answer, so a refusal before it stays up.
  on('tool.call', { tool: 'mcp__ccd_session__start_session' }, async ($, e, next) => {
    const { title, initiation } = e as { title?: unknown; initiation?: unknown }
    // Found before the call: an ask made while it runs is a new one, with no answer yet.
    const key =
      typeof title === 'string' && initiation === 'user_asked' ? await startLine($, title).catch(() => undefined) : undefined
    const r = await next(e)
    if (key) void noteStart($, key, r as StartAnswer).catch(() => undefined)

    return r
  })

  // One row above the prompt when the project needs you: organiser session only.
  on('ui.render', { component: 'AbovePrompt' }, async ($, e, next) => {
    const lv = await read($, live)
    const s = lv.state
    if (!lv.organiser || !s || (splitNeeds(s).yours.length === 0 && startRequested(s).length === 0) || lv.mode === 'offline' || e.props.hasSurvey) {
      return next(e)
    }
    const { Box, Text, Button } = $.ui.resolve(e) as UI
    const merge = splitNeeds(s).yours.find(n => n.reason === 'merge' && n.task)
    const approve: Action | undefined = merge?.task
      ? { kind: 'approve', task: merge.task }
      : undefined
    const starts = startRequested(s)
    const p = await read($, pending)
    const unsent = s.tasks.filter(t => starts.includes(t.id) && !p.result[startKey(t)]?.ok).map(t => t.id)
    const approved = merge?.task ? s.tasks.find(t => t.id === merge.task)?.approved : false

    return (
      <Box flexDirection="row" gap={1} justifyContent="space-between">
        <Text wrap="truncate-end">{bandText(s)}</Text>
        <Box flexDirection="row" gap={1}>
          {approve && !approved && (
            <Button key="band:approve" label={`Approve ${merge?.task}`} onPress={() => void run($, approve).catch(() => undefined)} />
          )}
          {unsent.length > 0 && !s.paused && (
            <Button
              key="band:start"
              label={unsent.length === 1 ? `Start ${unsent[0]}` : `Start ${unsent.length} tasks`}
              onPress={() => startTasks($, unsent).catch(() => undefined)}
            />
          )}
          <Button key="band:open" label="Open" onPress={() => void openPane($).catch(() => undefined)} />
        </Box>
      </Box>
    )
  })
}
