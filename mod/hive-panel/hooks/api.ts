// hived client: base URL, token, and one function per route the panel uses.
// Contract: hive/docs/v2-plan.md (write routes, token) and hived/src/http.rs.
import { atom, read } from 'claude-code'
import type { EngineInterface } from 'claude-code'

import type {
  Delivery,
  HiveEvent,
  HiveQuestion,
  ProjectState,
  ProjectSummary,
  TaskView,
} from '../types'
import { NO_CONNECT } from './values'

export const DEFAULT_PORT = 7473

/** What /hive-connect set for this session; port 0 means "not set". */
const connect = atom({ plugin: 'hive-panel', key: 'connect' } as const, NO_CONNECT, { shape: 'connect-2' })

/** A route's answer: the parsed body when ok, else a short line saying why. */
export type Answer<T> = { ok: true; value: T } | { ok: false; status: number; error: string }

/** The port: /hive-connect's, else `HIVE_PORT`, else 7473. */
export function pickPort(set: number, env: string | undefined): number {
  if (set > 0) return set
  const n = Number(env)

  return Number.isInteger(n) && n > 0 && n < 65536 ? n : DEFAULT_PORT
}

/** Where hived keeps its token: next to `$HIVE_DB` when set, else `~/.hive/token`. */
export function pickTokenFile(set: string, hiveDb: string | undefined, home: string): string {
  if (set) return set
  if (hiveDb) return `${hiveDb.replace(/[\\/][^\\/]*$/, '')}/token`

  return `${home}/.hive/token`
}

/** The command that opens `url` in the browser: `os` is `$OS`, `kernel` what `uname -s` says. */
export function browserCommand(os: string | undefined, kernel: string, url: string): string[] {
  if (os === 'Windows_NT') return ['rundll32', 'url.dll,FileProtocolHandler', url]

  return [kernel === 'Darwin' ? 'open' : 'xdg-open', url]
}

export async function baseUrl($: EngineInterface): Promise<string> {
  const c = await read($, connect)

  return `http://127.0.0.1:${pickPort(c.port, await $.env.get('HIVE_PORT'))}`
}

async function tokenFile($: EngineInterface): Promise<string> {
  const c = await read($, connect)
  const home = (await $.env.get('HOME')) || (await $.env.get('USERPROFILE')) || ''

  return pickTokenFile(c.tokenFile, await $.env.get('HIVE_DB'), home)
}

// The module's own copy; a 401 drops it so the next call reads the file again.
let token: string | undefined

async function readToken($: EngineInterface, fresh: boolean): Promise<string | undefined> {
  if (token !== undefined && !fresh) return token
  try {
    token = (await $.fs.read(await tokenFile($))).trim() || undefined
  } catch {
    token = undefined
  }

  return token
}

/** Forget the cached token (a reload, or /hive-connect changed the file). */
export function forgetToken(): void {
  token = undefined
}

/** `{error}` and status → one line for the pane: the route's own text when it gave one. */
export function errorLine(status: number, body: string): string {
  let msg = ''
  try {
    const parsed = JSON.parse(body) as { error?: unknown }
    if (typeof parsed.error === 'string') msg = parsed.error
  } catch {
    msg = body.trim().slice(0, 200)
  }
  if (status === 0) return msg || 'hived not running'
  if (status === 401) return msg ? `token refused: ${msg}` : 'token refused'
  if (status === 421) return 'hived refused the host'

  return msg || `hived answered ${status}`
}

async function call<T>(
  $: EngineInterface,
  method: 'GET' | 'POST',
  path: string,
  body?: unknown,
): Promise<Answer<T>> {
  const url = `${await baseUrl($)}${path}`
  const send = async (fresh: boolean) => {
    const headers: Record<string, string> = {}
    if (method === 'POST') {
      headers['content-type'] = 'application/json'
      const t = await readToken($, fresh)
      if (t) headers['x-hive-token'] = t
    }

    return $.http.fetch(url, {
      method,
      headers,
      body: method === 'POST' ? JSON.stringify(body ?? {}) : undefined,
      timeoutMs: 5000,
    })
  }
  let res
  try {
    res = await send(false)
    // hived may have made a new token since we read it: read the file again once.
    if (res.status === 401 && method === 'POST') res = await send(true)
  } catch (err) {
    return { ok: false, status: 0, error: errorLine(0, '') || String(err) }
  }
  if (!res.ok) return { ok: false, status: res.status, error: errorLine(res.status, res.text) }
  try {
    return { ok: true, value: JSON.parse(res.text) as T }
  } catch {
    return { ok: false, status: res.status, error: 'hived answered something that is not JSON' }
  }
}

function enc(s: string): string {
  return encodeURIComponent(s)
}

function proj(p: string): string {
  return `/api/projects/${enc(p)}`
}

export function getProjects($: EngineInterface): Promise<Answer<ProjectSummary[]>> {
  return call($, 'GET', '/api/projects')
}

export function getProject($: EngineInterface, p: string): Promise<Answer<ProjectState>> {
  return call($, 'GET', proj(p))
}

export function getEvents(
  $: EngineInterface,
  p: string,
  q: { task?: string; after?: number; limit?: number },
): Promise<Answer<HiveEvent[]>> {
  const parts: string[] = []
  if (q.task) parts.push(`task=${enc(q.task)}`)
  if (q.after) parts.push(`after=${q.after}`)
  if (q.limit) parts.push(`limit=${q.limit}`)

  return call($, 'GET', `${proj(p)}/events${parts.length ? `?${parts.join('&')}` : ''}`)
}

export function move($: EngineInterface, p: string, id: string, to: string, reason?: string): Promise<Answer<TaskView>> {
  return call($, 'POST', `${proj(p)}/tasks/${enc(id)}/move`, reason ? { to, reason } : { to })
}

export function tick($: EngineInterface, p: string, id: string, item: number, done = true): Promise<Answer<TaskView>> {
  return call($, 'POST', `${proj(p)}/tasks/${enc(id)}/tick`, { item, done })
}

export function release($: EngineInterface, p: string, id: string): Promise<Answer<TaskView>> {
  return call($, 'POST', `${proj(p)}/tasks/${enc(id)}/release`, {})
}

export function approve($: EngineInterface, p: string, id: string, note?: string): Promise<Answer<TaskView>> {
  return call($, 'POST', `${proj(p)}/tasks/${enc(id)}/approve`, note ? { note } : {})
}

export function answer($: EngineInterface, p: string, id: string, text: string): Promise<Answer<HiveQuestion>> {
  return call($, 'POST', `${proj(p)}/questions/${enc(id)}/answer`, { text })
}

/** The project's pause switch (T14): pausing a paused project, or resuming a running one, changes nothing. */
export function pause($: EngineInterface, p: string): Promise<Answer<unknown>> {
  return call($, 'POST', `${proj(p)}/pause`, { by: 'panel' })
}

export function resume($: EngineInterface, p: string): Promise<Answer<unknown>> {
  return call($, 'POST', `${proj(p)}/resume`, { by: 'panel' })
}

/** The actions waiting for a session (T17); a 404 from an older hived reads as none. */
export function getDeliveries($: EngineInterface, p: string): Promise<Answer<Delivery[]>> {
  return call($, 'GET', `${proj(p)}/deliveries`)
}

/** This session takes action `event`: hived records it once and refuses a second take (409). */
export function deliver($: EngineInterface, p: string, event: number, session: string): Promise<Answer<Delivery>> {
  return call($, 'POST', `${proj(p)}/deliveries/${event}`, { session })
}

/** This session couldn't hand action `event` in: give it back so it's pending again. */
export function giveBack($: EngineInterface, p: string, event: number, session: string): Promise<Answer<{ returned: number }>> {
  return call($, 'POST', `${proj(p)}/deliveries/${event}/return`, { session })
}

/** The stream URL for a project, after an event id (0: only new ones). */
export async function streamUrl($: EngineInterface, p: string, after: number): Promise<string> {
  return `${await baseUrl($)}${proj(p)}/stream${after > 0 ? `?after=${after}` : ''}`
}
