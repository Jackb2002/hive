// Write actions from the pane, band and commands: each through hived's token routes.
import { atom, read, update } from 'claude-code'
import type { EngineInterface } from 'claude-code'

import type { HiveEvent } from '../types'
import { answer, approve, getEvents, move, pause, release, resume, tick } from './api'
import type { Answer } from './api'
import { refreshSnapshot } from './live'
import { BOARD_VIEW, EMPTY_LIVE, NO_DRAFTS, NO_PENDING } from './values'

const pending = atom({ plugin: 'hive-panel', key: 'pending' } as const, NO_PENDING, { shape: 'pending-1' })
/** Text typed into the pane's inputs, by input key, so a button can send it. */
const drafts = atom({ plugin: 'hive-panel', key: 'drafts' } as const, NO_DRAFTS, { shape: 'drafts-1' })
const view = atom({ plugin: 'hive-panel', key: 'view' } as const, BOARD_VIEW, { shape: 'view-1' })
const live = atom({ plugin: 'hive-panel', key: 'live' } as const, EMPTY_LIVE, { shape: 'live-1' })

export type Action =
  | { kind: 'tick'; task: string; item: number }
  /** `text` left out: the answer box's draft, read when the button is pressed. */
  | { kind: 'answer'; question: string; text?: string }
  | { kind: 'approve'; task: string; note?: string }
  | { kind: 'send-back'; task: string; reason?: string }
  | { kind: 'release'; task: string }
  /** The project's pause switch (T14): no task. */
  | { kind: 'pause' }
  | { kind: 'resume' }

/** The key an action's busy flag and result line are kept under. */
export function actionKey(a: Action): string {
  switch (a.kind) {
    case 'tick':
      return `tick:${a.task}:${a.item}`
    case 'answer':
      return `answer:${a.question}`
    case 'pause':
    case 'resume':
      return a.kind
    default:
      return `${a.kind}:${a.task}`
  }
}

/** Calls the action's route. */
export function send($: EngineInterface, project: string, a: Action): Promise<Answer<unknown>> {
  switch (a.kind) {
    case 'tick':
      return tick($, project, a.task, a.item)
    case 'answer':
      return answer($, project, a.question, a.text ?? '')
    case 'approve':
      return approve($, project, a.task, a.note)
    case 'send-back':
      return move($, project, a.task, 'building', a.reason || undefined)
    case 'release':
      return release($, project, a.task)
    case 'pause':
      return pause($, project)
    case 'resume':
      return resume($, project)
  }
}

/** What to say when an action worked. */
export function doneLine(a: Action): string {
  switch (a.kind) {
    case 'tick':
      return `${a.task} item ${a.item} ticked`
    case 'answer':
      return `${a.question} answered`
    case 'approve':
      return `${a.task} approved for merge`
    case 'send-back':
      return `${a.task} sent back to building`
    case 'release':
      return `${a.task} released`
    case 'pause':
      return 'Paused: the stop gates skip, build and organise start nothing'
    case 'resume':
      return 'Resumed: checks are back on'
  }
}

/** Runs an action once at a time per key: busy while in flight, then its result line. */
export async function run(
  $: EngineInterface,
  a0: Action,
  opts: { draft?: boolean } = {},
): Promise<{ ok: boolean; text: string }> {
  const key = actionKey(a0)
  if (a0.kind === 'answer' && a0.text !== undefined && !a0.text.trim()) return { ok: false, text: 'Write an answer first' }
  const project = (await read($, live)).project
  if (!project) return { ok: false, text: 'hived has no project for this session' }
  if ((await read($, pending)).busy.includes(key)) return { ok: false, text: 'already sending' }
  await update($, pending, p => ({ ...p, busy: [...p.busy, key] }))
  // Only the pane's own card buttons (opts.draft) read their input now, as late as possible: what was
  // typed just before the press counts. The band and commands send only what they were given.
  const a = opts.draft ? await withDraft($, a0) : a0
  let out: { ok: boolean; text: string }
  try {
    const r =
      a.kind === 'answer' && !(a.text ?? '').trim()
        ? ({ ok: false, error: 'Write an answer first' } as const)
        : await send($, project, a)
    out = r.ok ? { ok: true, text: doneLine(a) } : { ok: false, text: r.error }
  } catch (err) {
    out = { ok: false, text: String(err).slice(0, 200) }
  }
  await update($, pending, p => ({
    busy: p.busy.filter(k => k !== key),
    result: { ...p.result, [key]: out },
  }))
  if (out.ok) {
    await refreshSnapshot($, project)
    // The input starts empty again; so do the task's note and reason boxes, so a stale one is never re-sent.
    const keys = [inputFor(a)]
    if ('task' in a) keys.push(`note:${a.task}`, `back:${a.task}`)
    await update($, drafts, d => {
      const next = { ...d }
      for (const k of keys) delete next[k]
      return next
    })
    const t = { ...typed }
    for (const k of keys) delete t[k]
    typed = t
  }

  return out
}

/**
 * What was typed, kept synchronously beside the atom: a button pressed right after typing reads
 * it even before the atom's update has landed.
 */
let typed: Record<string, string> = {}

/** Records the text typed into an input. */
export function setDraft($: EngineInterface, key: string, value: string): Promise<void> {
  typed = { ...typed, [key]: value }
  return update($, drafts, d => ({ ...d, [key]: value })).then(() => undefined)
}

/** Fills an action's missing text from its input's draft as it stands now (press time). */
async function withDraft($: EngineInterface, a: Action): Promise<Action> {
  const has = a.kind === 'answer' ? a.text !== undefined : a.kind === 'approve' ? a.note !== undefined : a.kind === 'send-back' ? a.reason !== undefined : true
  if (has) return a
  const k = inputFor(a)
  const text = (typed[k] ?? (await read($, drafts))[k] ?? '').trim()
  if (a.kind === 'answer') return { ...a, text }
  if (a.kind === 'approve') return text ? { ...a, note: text } : a
  if (a.kind === 'send-back') return { ...a, reason: text }
  return a
}

/** The input whose text an action sends. */
export function inputFor(a: Action): string {
  switch (a.kind) {
    case 'answer':
      return `ans:${a.question}`
    case 'approve':
      return `note:${a.task}`
    case 'send-back':
      return `back:${a.task}`
    default:
      return ''
  }
}

/**
 * Runs one of hive's skills in this session as if the person typed it (`/hive:merge T4`),
 * and keeps a line under the organiser buttons saying what happened.
 */
export async function runSkill($: EngineInterface, command: string, args: string): Promise<void> {
  const typed = `/${command}${args ? ` ${args}` : ''}`
  const say = (ok: boolean, text: string) =>
    update($, pending, p => ({ ...p, result: { ...p.result, org: { ok, text } } }))
  const known = (await $.command.list()).some(c => c.name === command)
  if (!known) {
    await say(false, `${typed} isn't available in this session: turn on the hive plugin here.`)
    return
  }
  await say(true, `Sent ${typed}: the session runs it when it's free.`)
  try {
    await $.command.run({ command, args })
  } catch (err) {
    await say(false, `${typed} didn't run: ${String(err).slice(0, 160)}`)
  }
}

/** Opens a task's detail with its timeline. */
export async function openTask($: EngineInterface, id: string): Promise<void> {
  const project = (await read($, live)).project
  let events: HiveEvent[] = []
  if (project) {
    const r = await getEvents($, project, { task: id, limit: 50 })
    if (r.ok) events = r.value.filter(e => e.kind !== 'tool.use')
  }
  await update($, view, () => ({ screen: 'task', id, events }))
}

export async function back($: EngineInterface): Promise<void> {
  await update($, view, () => ({ screen: 'board' }))
}

/** Parses `/hive-tick T4 2`, `/hive-approve T4 note…`, `/hive-answer Q3 text…`. */
export function parseCommand(name: string, args: string): Action | string {
  const [first = '', ...more] = args.trim().split(/\s+/)
  const id = first.toUpperCase()
  const rest = args.trim().slice(first.length).trim()
  switch (name) {
    case 'hive-tick': {
      const item = Number(more[0])
      if (!/^T\d+$/.test(id) || !Number.isInteger(item) || item < 1) return 'Usage: /hive-tick T4 2'
      return { kind: 'tick', task: id, item }
    }
    case 'hive-approve':
      if (!/^T\d+$/.test(id)) return 'Usage: /hive-approve T4 [note]'
      return rest ? { kind: 'approve', task: id, note: rest } : { kind: 'approve', task: id }
    case 'hive-answer':
      if (!/^Q\d+$/.test(id) || !rest) return 'Usage: /hive-answer Q3 <your answer>'
      return { kind: 'answer', question: id, text: rest }
    default:
      return `unknown command ${name}`
  }
}
