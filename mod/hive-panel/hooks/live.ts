// One detached loop per session: hived's snapshot, then its event stream; polling when the
// stream is down, and a plain "hived not running" state (no board) when hived is. Design: hive/docs/components/panel-mod.md.
import { atom, read, update } from 'claude-code'
import type { EngineInterface } from 'claude-code'

import type { Live, NeedsYouItem, ProjectState } from '../types'
import { EMPTY_LIVE, NO_CONNECT, NO_SEEN } from './values'
import { getDeliveries, getProject, getProjects, streamUrl } from './api'
import { deliverMine } from './deliver'
import { findProject, samePath } from './project'

const live = atom({ plugin: 'hive-panel', key: 'live' } as const, EMPTY_LIVE, { shape: 'live-1' })
const connect = atom({ plugin: 'hive-panel', key: 'connect' } as const, NO_CONNECT, { shape: 'connect-2' })

/** Needs-you keys already toasted, so each is raised once. */
const seen = atom({ plugin: 'hive-panel', key: 'seen' } as const, NO_SEEN, { shape: 'seen-1' })

export const POLL_MS = 3000
export const STREAM_MS = 600_000
export const BACKOFF_MIN = 1000
export const BACKOFF_MAX = 30_000
/** hived pings a quiet stream every 5 s (T2): this long with nothing at all means it is dead. */
export const QUIET_MS = 15_000

/** Events that change nothing the pane shows: no snapshot refetch for these. */
const QUIET = new Set(['tool.use'])

// ---- SSE parsing (pure) ----

export type SseEvent = { id: number; data: string }

/**
 * Splits buffered stream text into whole events (blank-line separated) and what is left
 * for the next piece. Comments (`: ping`) and fields other than `id`/`data` are skipped.
 */
export function parseSse(buffer: string): { events: SseEvent[]; rest: string } {
  const text = buffer.replace(/\r\n?/g, '\n')
  const blocks = text.split('\n\n')
  const rest = blocks.pop() ?? ''
  const events: SseEvent[] = []
  for (const block of blocks) {
    let id = NaN
    const data: string[] = []
    for (const line of block.split('\n')) {
      if (line.startsWith(':')) continue
      const m = /^([a-z]+):\s?(.*)$/.exec(line)
      if (!m) continue
      if (m[1] === 'id') id = Number(m[2])
      if (m[1] === 'data') data.push(m[2])
    }
    if (data.length) events.push({ id: Number.isFinite(id) ? id : 0, data: data.join('\n') })
  }

  return { events, rest }
}

/** The kind of an event's JSON, '' when it doesn't parse. */
export function eventKind(data: string): string {
  try {
    return String((JSON.parse(data) as { kind?: unknown }).kind ?? '')
  } catch {
    return ''
  }
}

export function nextBackoff(ms: number): number {
  return Math.min(BACKOFF_MAX, Math.max(BACKOFF_MIN, ms * 2))
}

// ---- What the snapshot means (pure) ----

/** Needs-you items: the person's, and those the organiser has first (conveyor mode). */
export function splitNeeds(s: ProjectState): { yours: NeedsYouItem[]; organiser: NeedsYouItem[] } {
  const first = new Set(s.conveyor?.with_organiser ?? [])
  const has = (n: NeedsYouItem) => first.has(n.question ?? n.task ?? '')

  return { yours: s.needs_you.filter(n => !has(n)), organiser: s.needs_you.filter(has) }
}

/** "kiln · 1 building · 1 in review · 2 needs you · 3 ready" from hived's state. */
export function liveStatusLine(s: ProjectState): string {
  const count = (st: string) => s.tasks.filter(t => t.stage === st).length
  const parts = [s.name]
  const building = count('building') + count('verifying')
  if (building) parts.push(`${building} building`)
  if (count('review')) parts.push(`${count('review')} in review`)
  const needs = splitNeeds(s).yours.length
  if (needs) parts.push(`${needs} need${needs === 1 ? 's' : ''} you`)
  const ready = s.tasks.filter(t => t.ready).length
  if (ready) parts.push(`${ready} ready`)
  if (parts.length === 1) parts.push(`${count('done')}/${s.tasks.length} done`)

  return parts.join(' · ')
}

/** A needs-you item's identity, for toasting it once. */
export function itemKey(n: NeedsYouItem): string {
  return `${n.reason}:${n.task ?? ''}:${n.question ?? ''}`
}

/** One line for a needs-you item: "T4 ready to merge". */
export function itemLine(n: NeedsYouItem, s: ProjectState): string {
  const task = s.tasks.find(t => t.id === n.task)
  switch (n.reason) {
    case 'merge':
      return `${n.task} ready to merge`
    case 'manual-check': {
      const open = task?.done_when.filter(c => c.manual && !c.done).length ?? 0
      return `${n.task} ${open} manual check${open === 1 ? '' : 's'}`
    }
    case 'answer':
      return `${n.question ?? n.task} needs an answer`
    default:
      return `${n.task ?? n.question ?? ''} ${n.detail}`.trim()
  }
}

// ---- The loop ----

async function setLive($: EngineInterface, patch: Partial<Live>): Promise<Live> {
  const prev = await read($, live)
  const next = { ...prev, ...patch, at: await $.clock.now() }
  const changed =
    JSON.stringify({ ...prev, at: 0 }) !== JSON.stringify({ ...next, at: 0 })
  if (changed) await update($, live, () => next)

  return next
}

/** Is this session the project's organiser? Title ends ": Organiser", or its root is the main checkout. */
export async function isOrganiser($: EngineInterface, main: string): Promise<boolean> {
  const forced = (await read($, connect)).organiser
  if (forced !== 'auto') return forced === 'on'
  if (main && samePath(await $.session.root(), main)) return true
  try {
    // The app's own session tools (desktop app only); a terminal session has none.
    const r = (await $.mcp.call('ccd_session_mgmt', 'get_session', { session_id: 'self' })) as unknown
    const title = /"title"\s*:\s*"([^"]*)"/.exec(JSON.stringify(r))?.[1] ?? ''

    return /:\s*Organiser$/i.test(title.replace(/\\"/g, '"'))
  } catch {
    return false
  }
}

/** At most this many new items are named in one toast; the rest are counted. */
const TOAST_ITEMS = 3

/** The one toast for the items new in a refresh: "hive · T4 ready to merge", or "hive · 2 new: …". */
function toastLine(fresh: NeedsYouItem[], s: ProjectState): string {
  const lines = fresh.slice(0, TOAST_ITEMS).map(n => itemLine(n, s))
  if (fresh.length === 1) return `hive · ${lines[0]}`
  const more = fresh.length - lines.length

  return `hive · ${fresh.length} new: ${lines.join(' · ')}${more ? ` · and ${more} more` : ''}`
}

/** Toast (and notify, if they've left) each needs-you item not seen before. First load only records. */
async function raiseNew($: EngineInterface, s: ProjectState, first: boolean): Promise<void> {
  const known = new Set(await read($, seen))
  // Those the organiser has first aren't recorded, so one it passes on is raised then.
  const { yours } = splitNeeds(s)
  const now = yours.map(itemKey)
  const fresh = yours.filter(n => !known.has(itemKey(n)))
  // Keep only what still needs you, so an item that comes back is raised again.
  await update($, seen, () => now)
  if (first || fresh.length === 0) return
  const lo = await read($, live)
  if (!lo.organiser) return
  // One toast for them all: on the bar only one of a mod's lines waits, so one each would push the
  // others out unseen. The app drops a key without `place: 'bar'`, or with other than letters, digits, _ and -.
  $.ui.toast(toastLine(fresh, s), { place: 'bar', key: 'hive_needs_you' })
  for (const n of fresh) {
    const line = `hive · ${itemLine(n, s)}`
    void $.ui
      .notify(line, { title: `hive · ${s.name}`, key: `hive:${itemKey(n)}`, untilBack: true })
      .catch(() => undefined)
  }
}

/** Fetches the snapshot and stores it; false when hived didn't answer. */
export async function refreshSnapshot($: EngineInterface, project: string, first = false): Promise<boolean> {
  const r = await getProject($, project)
  if (!r.ok) return false
  const s = r.value
  const lastEvent = Math.max(
    (await read($, live)).lastEvent,
    ...((s as unknown as { events?: { id?: number }[] }).events ?? []).map(e => e.id ?? 0),
  )
  // The snapshot's own event list isn't shown: drop it to keep the stored value small.
  const d = await getDeliveries($, project)
  const deliveries = d.ok ? d.value : []
  const state: ProjectState = {
    name: s.name,
    root: s.root,
    tasks: s.tasks,
    needs_you: s.needs_you,
    open_questions: s.open_questions,
    paused: s.paused ?? null,
    deliveries,
    ...(s.gates ? { gates: s.gates } : {}),
    ...(s.conveyor ? { conveyor: s.conveyor } : {}),
  }
  await setLive($, { state, project, lastEvent })
  $.ui.status(liveStatusLine(state))
  await raiseNew($, state, first)
  // Actions the person took that are meant for this session: take them and hand them in.
  await deliverMine($, project, deliveries, (await read($, live)).organiser)

  return true
}

/**
 * The stream went quiet: what the pane shows may be stale, so drop hived's state (the pane
 * says "reconnecting…", with no board) until the next snapshot comes in.
 */
async function reconnecting($: EngineInterface, project: string): Promise<void> {
  await setLive($, { mode: 'starting', state: null, note: 'reconnecting…' })
  $.ui.status(`${project} · reconnecting…`)
}

/** hived is down or not answering: the pane says so (no board: it lives only in hived). */
async function offline($: EngineInterface, note: string): Promise<void> {
  const lo = await setLive($, { mode: 'offline', note })
  // Only where this session was already on a hive project: other folders' sessions stay quiet.
  $.ui.status(lo.project ? `${lo.project} · offline` : undefined)
}

let running = false
let stopped = false

/** Starts the session's loop once; it runs until the module unloads. */
export function startLive($: EngineInterface): void {
  if (running) return
  running = true
  stopped = false
  void loop($)
    .catch(() => undefined)
    .finally(() => {
      running = false
    })
}

export function stopLive(): void {
  stopped = true
  current?.abort()
}

let current: AbortController | undefined

/** Drops the open stream so the loop reconnects now with the latest settings. */
export function kickLive(): void {
  current?.abort()
}

async function waitPolling($: EngineInterface, project: string, ms: number): Promise<void> {
  // While the stream is down but hived answers, keep the pane fresh every 3 s.
  for (let left = ms; left > 0 && !stopped; left -= POLL_MS) {
    await $.clock.sleep(Math.min(POLL_MS, left))
    if (project && !(await refreshSnapshot($, project))) return
  }
}

async function loop($: EngineInterface): Promise<void> {
  let backoff = BACKOFF_MIN
  let first = true
  while (!stopped) {
    const projects = await getProjects($)
    if (!projects.ok) {
      await offline($, projects.status === 0 ? 'hived not running' : projects.error)
      await $.clock.sleep(backoff)
      backoff = nextBackoff(backoff)
      continue
    }
    const pin = (await read($, connect)).project
    const pinned = pin ? projects.value.find(p => p.name === pin) : undefined
    const found = pinned ? { project: pinned, main: pinned.root.replace(/\/+$/, '') } : await findProject($, projects.value)
    if (!found) {
      await setLive($, { mode: 'no-project', project: '', state: null, note: 'hived has no project for this folder' })
      $.ui.status(undefined)
      await $.clock.sleep(BACKOFF_MAX)
      continue
    }
    const name = found.project.name
    const prev = await read($, live)
    if (prev.project !== name || prev.main !== found.main) {
      await setLive($, {
        project: name,
        main: found.main,
        organiser: await isOrganiser($, found.main),
        lastEvent: prev.project === name ? prev.lastEvent : 0,
      })
    }
    if (!(await refreshSnapshot($, name, first))) {
      await offline($, 'hived not answering')
      await $.clock.sleep(backoff)
      backoff = nextBackoff(backoff)
      continue
    }
    first = false
    await setLive($, { mode: 'live', note: '' })
    const healthy = await follow($, name)
    if (healthy) {
      backoff = BACKOFF_MIN
    } else {
      await setLive($, { mode: 'polling', note: 'stream down, polling' })
      await waitPolling($, name, backoff)
      backoff = nextBackoff(backoff)
    }
  }
}

/**
 * Follows the stream from the last event id until it ends (hived restarts, or the 10 min
 * cut). True when it was a working stream, so the next reconnect needs no backoff.
 */
async function follow($: EngineInterface, project: string): Promise<boolean> {
  const after = (await read($, live)).lastEvent
  const ctl = (current = new AbortController())
  const url = await streamUrl($, project, after)
  let feed: ReturnType<EngineInterface['http']['stream']>
  try {
    feed = $.http.stream(url, { timeoutMs: STREAM_MS, headers: { accept: 'text/event-stream' } }, { signal: ctl.signal })
  } catch {
    // A Claude Code too old to stream: the loop polls instead.
    return false
  }
  feed.result.catch(() => undefined)
  const t0 = Date.now()
  let buffer = ''
  let gotEvent = false
  let pieces = 0
  // Any piece, a `: ping` included, proves the stream alive; QUIET_MS without one drops it.
  let heard = await $.clock.now()
  let quiet = false
  // While a piece is being handled (a snapshot refresh can take seconds) the stream isn't read,
  // so its pings wait unread: that time doesn't count as silence.
  let busy = false
  const watch = new AbortController()
  // Settles only when the stream has gone quiet or was aborted (kick, stop); raced against each
  // read, since a read that never comes back may not end on the abort alone.
  const silence = new Promise<never>((_, reject) => {
    ctl.signal.addEventListener('abort', () => reject(new Error('stream aborted')))
    void (async () => {
      while (!watch.signal.aborted) {
        const left = busy ? QUIET_MS : heard + QUIET_MS - (await $.clock.now())
        if (left <= 0) {
          quiet = true
          reject(new Error('stream quiet'))
          ctl.abort()
          return
        }
        await $.clock.sleep(left, { signal: watch.signal })
      }
    })().catch(() => undefined)
  })
  silence.catch(() => undefined)
  const pieces$ = feed[Symbol.asyncIterator]()
  try {
    for (;;) {
      const step = await Promise.race([pieces$.next(), silence])
      if (step.done || stopped) break
      const piece = step.value
      busy = true
      try {
        pieces++
        buffer += piece.text ?? ''
        const { events, rest } = parseSse(buffer)
        buffer = rest
        if (events.length === 0) continue
        gotEvent = true
        const last = Math.max(...events.map(e => e.id))
        if (last > 0) await setLive($, { lastEvent: last })
        if (events.some(e => !QUIET.has(eventKind(e.data)))) await refreshSnapshot($, project)
      } finally {
        heard = await $.clock.now()
        busy = false
      }
    }
    const res = await Promise.race([feed.result, silence])
    if (!res.ok) return false
  } catch {
    // Quiet too long: say so, and reconnect at once from the last event.
    if (quiet && !stopped) {
      await reconnecting($, project)
      return true
    }
    // Kicked (new settings) or stopped: reconnect at once, no backoff.
    if (ctl.signal.aborted) return true
    // Cut at the timeout or the size limit, or hived went away: reconnect.
    return gotEvent || Date.now() - t0 > 5000
  } finally {
    watch.abort()
    // Leaving early (stopped, or quiet) cancels the request, as leaving a for-await did.
    void pieces$.return?.(undefined)?.catch(() => undefined)
  }
  // A stream that closed with nothing: count it working only if it lasted.
  return pieces > 0 || Date.now() - t0 > 5000
}
