// Starting tasks (T26): a start request opens nothing by itself. The person presses Start here, and
// that press lets the organiser's turn open the session, since the app starts one only when the
// person asked. Why: hive/docs/research/desktop-app.md#can-a-mod-open-a-new-session-t26.
import { atom, read, update } from 'claude-code'
import type { EngineInterface } from 'claude-code'

import type { TaskView } from '../types'
import { deliver } from './api'
import { EMPTY_LIVE, NO_PENDING } from './values'

const pending = atom({ plugin: 'hive-panel', key: 'pending' } as const, NO_PENDING, { shape: 'pending-1' })
const live = atom({ plugin: 'hive-panel', key: 'live' } as const, EMPTY_LIVE, { shape: 'live-1' })

/** Where a task's start line is kept: per request, so a new ask starts with none. */
export function startKey(t: TaskView): string {
  return `start:${t.id}:${t.start_requested ?? ''}`
}

/**
 * Asks this session's model to start `ids`, in a turn that counts as the person's. Call it from the
 * press and return its promise there: `consent` holds only until the press's handler returns.
 */
export async function startTasks($: EngineInterface, ids: string[]): Promise<void> {
  const { state, project } = await read($, live)
  // Drawn before the last change (a claim since then), a button may name a task that can't start.
  const tasks = (state?.tasks ?? []).filter(t => ids.includes(t.id) && t.stage === 'planned')
  if (!state || tasks.length === 0) return
  const keys = tasks.map(startKey)
  if ((await read($, pending)).busy.some(k => keys.includes(k))) return
  // A requested task's card says how it went; the line under the organiser buttons is for the others.
  const lines = tasks.every(t => t.start_requested) ? keys : ['org', ...keys]
  const say = (ok: boolean, text: string) =>
    update($, pending, p => ({
      busy: p.busy.filter(k => !keys.includes(k)),
      result: { ...p.result, ...Object.fromEntries(lines.map(k => [k, { ok, text }])) },
    }))
  if (state.paused) return void (await say(false, 'hive is paused: press Resume first'))
  await update($, pending, p => ({ ...p, busy: [...p.busy, ...keys] }))
  const names = tasks.map(t => t.id).join(' ')
  const command = `/hive:organise start ${names}`
  try {
    if (!(await $.command.list()).some(c => c.name === 'hive:organise')) {
      return void (await say(false, `${command} isn't available in this session: turn on the hive plugin here.`))
    }
    const r = await $.prompt.submit({
      text: `The person pressed Start for ${names} in the hive panel: run \`${command}\` now.`,
      consent: `Pressed Start for ${names} in the hive panel`,
    })
    if (r.drop !== undefined) return void (await say(false, `${command} didn't run: ${String(r.drop).slice(0, 160)}`))
  } catch (err) {
    return void (await say(false, `${command} didn't run: ${String(err).slice(0, 160)}`))
  }
  await say(true, `Asked this session to start ${names}`)
  // The requests are in hand: nothing else needs to pick them up.
  const me = await $.session.id()
  for (const d of state.deliveries ?? []) {
    if (d.kind === 'start.requested' && tasks.some(t => t.id === d.task)) await deliver($, project, d.event, me)
  }
}

/** What the app answered when the model asked it to open a session, as far as the panel needs it. */
export type StartAnswer = { deny?: string; isError?: boolean; text?: string }

/** Null when the app opened the session (its answer names the new `local_…` id), else its words. */
export function refusal(r: StartAnswer): string | null {
  const text = (r.deny ?? r.text ?? '').trim()
  if (r.deny === undefined && !r.isError && /\blocal_[\w-]+/.test(text)) return null

  return text.split(/\r?\n/)[0]?.slice(0, 300) || 'the app gave no reason'
}

/** Puts the app's answer to a child's start (title `Kiln : T3 Hotkeys`) on that task's card. */
export async function noteStart($: EngineInterface, title: string, r: StartAnswer): Promise<void> {
  const id = /:\s*(T\d+)\b/.exec(title)?.[1]
  const t = (await read($, live)).state?.tasks.find(x => x.id === id)
  if (!t) return
  const why = refusal(r)
  await update($, pending, p => ({
    ...p,
    result: {
      ...p.result,
      [startKey(t)]: why === null ? { ok: true, text: 'Session opened' } : { ok: false, text: `Not started: ${why}` },
    },
  }))
}
