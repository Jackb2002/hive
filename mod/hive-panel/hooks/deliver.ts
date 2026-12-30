// Actions reaching the session they're for (T17): hived keeps what's pending; this session
// takes the ones meant for it and submits each as a prompt, so the model acts on it without
// anyone typing. Design: hive/docs/components/dashboard.md#actions-reach-the-session-theyre-for-t17.
import type { EngineInterface } from 'claude-code'

import type { Delivery } from '../types'
import { deliver, giveBack } from './api'

/**
 * The pending actions this session should take: its own by id, and the organiser's if it is one.
 * Never a start request: it waits for the person's press on Start (starts.ts).
 */
export function mine(list: Delivery[], me: string, organiser: boolean): Delivery[] {
  return list.filter(d => d.kind !== 'start.requested' && (d.to.session ? d.to.session === me : d.to.organiser && organiser))
}

/** One line for a card while its action waits. */
export function waitingLine(d: Delivery): string {
  const whose = d.task ? `${d.task}'s session` : 'the session that asked'
  if (d.kind === 'start.requested') return "press Start in the organiser session's hive panel"
  if (d.gone) return `${whose} has ended: this waits until it's back`
  if (!d.to.session) return 'waiting for the organiser session to pick this up'

  return `waiting for ${whose} to pick this up`
}

// Actions this module instance has taken, so a second refresh before hived's answer shows
// doesn't try again (hived would refuse it anyway).
const taking = new Set<number>()

/** Takes and submits this session's pending actions. Returns how many were submitted. */
export async function deliverMine(
  $: EngineInterface,
  project: string,
  list: Delivery[],
  organiser: boolean,
): Promise<number> {
  if (list.length === 0) return 0
  let me = ''
  try {
    me = await $.session.id()
  } catch {
    return 0
  }
  if (!me) return 0
  let sent = 0
  for (const d of mine(list, me, organiser)) {
    if (taking.has(d.event)) continue
    taking.add(d.event)
    const r = await deliver($, project, d.event, me)
    // 409: another session (or an earlier run of this one) took it. Anything else: try later.
    if (!r.ok) {
      if (r.status !== 409) taking.delete(d.event)
      continue
    }
    sent++
    // Queued now; the turn starts once the session is idle. If the engine refuses it, give the
    // action back to hived so it stays pending (and shows as waiting) instead of being lost.
    const failed = async (why: string) => {
      await giveBack($, project, d.event, me).catch(() => undefined)
      taking.delete(d.event)
      $.ui.toast(`hive · couldn't hand ${d.task ?? d.question ?? 'an action'} to this session (${why.slice(0, 120)}); it stays waiting`)
    }
    void $.prompt
      .submit({ text: d.text })
      .then(res => {
        if (res && typeof res === 'object' && 'drop' in res && res.drop) void failed('a hook dropped it')
      })
      .catch((err: unknown) => void failed(String(err)))
  }

  return sent
}
