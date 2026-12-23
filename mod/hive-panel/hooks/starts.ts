// Starting tasks (T26): a start request opens nothing by itself. The person presses Start here, and
// that press lets the organiser's turn open the session, since the app starts one only when the
// person asked. Why: hive/docs/research/desktop-app.md#can-a-mod-open-a-new-session-t26.
import { atom, read, update } from 'claude-code'
import type { EngineInterface } from 'claude-code'

import type { Delivery, TaskView } from '../types'
import { deliver, giveBack } from './api'
import { EMPTY_LIVE, NO_PENDING } from './values'

const pending = atom({ plugin: 'hive-panel', key: 'pending' } as const, NO_PENDING, { shape: 'pending-1' })
const live = atom({ plugin: 'hive-panel', key: 'live' } as const, EMPTY_LIVE, { shape: 'live-1' })

/**
 * Where a task's start line is kept: per request and per stay in its stage, so a new ask, or a task
 * that comes back to planned, starts with none.
 */
export function startKey(t: TaskView): string {
  return `start:${t.id}:${t.stage_since}:${t.start_requested ?? ''}`
}

/**
 * Tasks a press is being sent for. Marked before the first await, so two presses at once send one
 * prompt; not in `$.state`, where a reload while the session is busy would leave them marked.
 */
const sending = new Set<string>()

/** Requests this session took: a snapshot from before the take still lists them. */
const took = new Set<number>()

/** Sets the start line of each task, by `startKey`; `org` is the line under the organiser buttons. */
async function say($: EngineInterface, keys: string[], ok: boolean, text: string): Promise<void> {
  await update($, pending, p => ({ ...p, result: { ...p.result, ...Object.fromEntries(keys.map(k => [k, { ok, text }])) } }))
}

/**
 * Asks this session's model to start `ids`, in a turn that counts as the person's. Call it from the
 * press and return its promise there: `consent` holds only until the press's handler returns.
 * `onCard`: pressed on the task's own card, where its start line can be read; elsewhere what went
 * wrong is a toast too.
 */
export async function startTasks($: EngineInterface, ids: string[], onCard = false): Promise<void> {
  const mine = ids.filter(id => !sending.has(id))
  mine.forEach(id => sending.add(id))
  try {
    if (mine.length > 0) await sendStart($, mine, onCard)
  } finally {
    mine.forEach(id => sending.delete(id))
  }
}

const ELSEWHERE = 'another organiser session has this start: press Start again on this card to start it from here'

/** Takes a task's start request: its event, undefined when there is none left to take, or why not. */
async function take(
  $: EngineInterface,
  project: string,
  waiting: Delivery[] | undefined,
  t: TaskView,
  me: string,
  onCard: boolean,
): Promise<number | undefined | string> {
  const d = waiting?.find(x => x.kind === 'start.requested' && x.task === t.id)
  if (d && took.has(d.event)) return undefined
  if (!d) {
    // Taken already: by this session if the card has a line from it, else by another. Only a press on
    // the card, where the person has read that, starts it here all the same.
    const line = (await read($, pending)).result[startKey(t)]
    return line && (onCard || line.text !== ELSEWHERE) ? undefined : ELSEWHERE
  }
  if (!me) return 'Not sent: this session has no id yet, press again'
  const r = await deliver($, project, d.event, me)
  if (r.ok) {
    took.add(d.event)
    return d.event
  }

  return r.status === 409 ? ELSEWHERE : `Not sent: ${r.error}`
}

async function sendStart($: EngineInterface, ids: string[], onCard: boolean): Promise<void> {
  const fail = async (keys: string[], text: string, about = '') => {
    if (!onCard) $.ui.toast(`hive · ${about}${text}`)
    await say($, keys, false, text)
  }
  const { state, project } = await read($, live)
  // A pause row at the top of the pane says why nothing starts.
  if (!state || state.paused) return
  // Drawn before the last change (a claim since then), a button may name a task that can't start.
  let tasks = state.tasks.filter(t => ids.includes(t.id) && t.stage === 'planned')
  if (!(await $.command.list()).some(c => c.name === 'hive:organise')) {
    return fail(['org', ...tasks.map(startKey)], "/hive:organise isn't available in this session: turn on the hive plugin here.")
  }
  // Take each request first: hived gives it to one session, so two organiser windows start it once.
  const me = await $.session.id().catch(() => '')
  const taken = new Map<string, number>()
  for (const t of tasks.filter(x => x.start_requested)) {
    const r = await take($, project, state.deliveries, t, me, onCard)
    if (typeof r === 'number') taken.set(t.id, r)
    if (typeof r !== 'string') continue
    await fail([startKey(t)], r, `${t.id}: `)
    tasks = tasks.filter(x => x !== t)
  }
  // Claimed while this was asking hived: nothing left to start.
  const now = (await read($, live)).state?.tasks
  if (now) tasks = tasks.filter(t => now.some(x => x.id === t.id && x.stage === 'planned'))
  if (tasks.length === 0) return
  const names = tasks.map(t => t.id).join(' ')
  const command = `/hive:organise start ${names}`
  // A requested task's card says how it went; the line under the organiser buttons is for the others.
  const keys = [...(tasks.every(t => t.start_requested) ? [] : ['org']), ...tasks.map(startKey)]
  // Before the submit: that waits for the running turn to end.
  await say($, keys, true, `Asked this session to start ${names}: it does when it's free`)
  let why = ''
  try {
    const r = await $.prompt.submit({
      text: `The person pressed Start for ${names} in the hive panel: run \`${command}\` now.`,
      consent: `Pressed Start for ${names} in the hive panel`,
    })
    if (r.drop === undefined) return
    why = String(r.drop)
  } catch (err) {
    why = String(err)
  }
  await fail(keys, `${command} didn't run: ${why.slice(0, 160)}`)
  for (const t of tasks) {
    const event = taken.get(t.id)
    if (event === undefined) continue
    took.delete(event)
    await giveBack($, project, event, me)
  }
}

/** What the app answered when the model asked it to open a session, as far as the panel needs it. */
export type StartAnswer = { deny?: string; isError?: boolean; text?: string }

/** Null when the app opened the session (it answers `Started session "…"`), else its words. */
export function refusal(r: StartAnswer): string | null {
  const text = (r.deny ?? r.text ?? '').trim()
  if (r.deny === undefined && !r.isError && /^Started session\b/.test(text)) return null

  return [...text.replace(/\s+/g, ' ')].slice(0, 300).join('') || 'the app gave no reason'
}

/** The start line a child's session title (`Kiln : T3 Hotkeys`) belongs to, if it's a task here. */
export async function startLine($: EngineInterface, title: string): Promise<string | undefined> {
  const id = /:\s*(T\d+)\b/.exec(title)?.[1]
  const t = (await read($, live)).state?.tasks.find(x => x.id === id)

  return t && startKey(t)
}

/** Puts the app's answer to a child's start on that task's card. */
export async function noteStart($: EngineInterface, key: string, r: StartAnswer): Promise<void> {
  const why = refusal(r)
  await say($, [key], why === null, why === null ? 'Session opened' : `Not started: ${why}`)
}
