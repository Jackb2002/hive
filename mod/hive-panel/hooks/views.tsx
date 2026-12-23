// Pane trees: needs-you box, board columns, task detail, the no-hived state, organiser row.
// Each takes the surface's elements and plain values; handlers come from register.tsx.
import type { Elements } from 'claude-code'

import type { Delivery, HiveEvent, HiveQuestion, Live, NeedsYouItem, Pending, ProjectState, TaskView } from '../types'
import type { Action } from './actions'
import { actionKey } from './actions'
import { waitingLine } from './deliver'
import { startKey } from './starts'
import { itemKey, itemLine, liveStatusLine, splitNeeds } from './live'

export type UI = Elements['desktop']

export type Handlers = {
  act: (a: Action) => void
  draft: (key: string, value: string) => void
  open: (id: string) => void
  back: () => void
  mergeNext: (id?: string) => void
  /** Its promise goes back to the press: the start counts as the person's only until that ends. */
  start: (ids: string[], onCard?: boolean) => Promise<void>
  dashboard: () => void
}

/** The stages in route order (hive/docs/stages.md). Unknown stages go last. */
export const STAGES = [
  'backlog',
  'spec',
  'planned',
  'building',
  'verifying',
  'review',
  'needs-you',
  'done',
  'blocked',
] as const

const cap = (s: string) => (s ? s[0].toUpperCase() + s.slice(1) : s)

/** "12m", "3h", "2d" since an ISO time. */
export function since(iso: string, now: number): string {
  const t = Date.parse(iso)
  if (!Number.isFinite(t)) return ''
  const m = Math.max(0, Math.round((now - t) / 60000))
  if (m < 60) return `${m}m`
  if (m < 60 * 48) return `${Math.round(m / 60)}h`

  return `${Math.round(m / 1440)}d`
}

/** "Developer · Senior": the task's role (default developer) and its claim's level. */
export function roleLevel(t: TaskView): string {
  return [cap(t.role ?? 'developer'), cap(t.claim?.level ?? '')].filter(Boolean).join(' · ')
}

/**
 * A question's `context`: lines starting "- " are the short options, one answer each; the
 * rest is the link or note.
 */
export function parseContext(context: string | null | undefined): { options: string[]; rest: string } {
  const options: string[] = []
  const rest: string[] = []
  for (const line of (context ?? '').split(/\r?\n/)) {
    const m = /^\s*-\s+(\S.*?)\s*$/.exec(line)
    if (m) options.push(m[1])
    else if (line.trim()) rest.push(line.trim())
  }

  return { options, rest: rest.join('\n') }
}

function buttonLabel(label: string, key: string, pending: Pending): string {
  return pending.busy.includes(key) ? `${label}…` : label
}

function resultLine(ui: UI, key: string, pending: Pending) {
  const { Text } = ui
  const r = pending.result[key]
  if (!r) return null

  return (
    <Text color={r.ok ? 'success' : 'error'} wrap="truncate-end">
      {r.text}
    </Text>
  )
}

/** One needs-you item with its actions. */
function needsItem(ui: UI, n: NeedsYouItem, s: ProjectState, pending: Pending, drafts: Record<string, string>, hs: Handlers) {
  const { Box, Text, Button, Input } = ui
  const task = s.tasks.find(t => t.id === n.task)
  const title = task ? `${task.id} ${task.title}` : (n.task ?? '')

  if (n.reason === 'manual-check' && task) {
    const items = task.done_when
      .map((c, i) => ({ ...c, item: i + 1 }))
      .filter(c => c.manual && !c.done)
    const backInput = `back:${task.id}`
    const sendBack: Action = { kind: 'send-back', task: task.id }
    const sbKey = actionKey(sendBack)
    return (
      <Box flexDirection="column">
        <Text bold wrap="truncate-end">{title}</Text>
        {items.map(c => {
          const a: Action = { kind: 'tick', task: task.id, item: c.item }
          const key = actionKey(a)
          return (
            <Box flexDirection="column">
              <Box flexDirection="row" gap={1} justifyContent="space-between">
                <Box flexGrow={1} flexDirection="column">
                  {c.text
                    .replace(/^Manual check:\s*/, '')
                    .split(/\r?\n/)
                    .map(line => (
                      <Text wrap="wrap">{line}</Text>
                    ))}
                </Box>
                <Button key={key} label={buttonLabel('Yes', key, pending)} variant="primary" onPress={() => hs.act(a)} />
              </Box>
              {resultLine(ui, key, pending)}
            </Box>
          )
        })}
        {items.length > 0 && (
          <Box flexDirection="row" gap={1}>
            <Button key={sbKey} plain label={buttonLabel('No, send back', sbKey, pending)} onPress={() => hs.act(sendBack)} />
            <Box flexGrow={1}>
              <Input
                key={backInput}
                placeholder="what's wrong? (optional)"
                onInput={(v: string) => hs.draft(backInput, v)}
                onSubmit={(v: string) => hs.draft(backInput, v)}
              />
            </Box>
          </Box>
        )}
        {resultLine(ui, sbKey, pending)}
      </Box>
    )
  }

  if (n.reason === 'answer' && n.question) {
    const q = s.open_questions.find(x => x.id === n.question) as (HiveQuestion & { context?: string | null }) | undefined
    const input = `ans:${n.question}`
    const a: Action = { kind: 'answer', question: n.question }
    const key = actionKey(a)
    return (
      <Box flexDirection="column">
        <Text bold wrap="wrap">
          {n.question} {q?.text ?? n.detail}
        </Text>
        {task && <Text dimColor wrap="truncate-end">blocks {title}</Text>}
        {parseContext(q?.context).rest !== '' && <Text dimColor wrap="wrap">{parseContext(q?.context).rest}</Text>}
        <Box flexDirection="row" gap={1} flexWrap="wrap">
          {parseContext(q?.context).options.map((o, i, all) => {
            const oa: Action = { kind: 'answer', question: n.question as string, text: o }
            const k = `opt:${n.question}:${o}`
            return <Button key={all.indexOf(o) === i ? k : `${k}#${i}`} label={o} onPress={() => hs.act(oa)} />
          })}
        </Box>
        <Box flexDirection="row" gap={1}>
          <Box flexGrow={1}>
            <Input
              key={input}
              placeholder="type an answer…"
              onInput={(v: string) => hs.draft(input, v)}
              onSubmit={(v: string) => hs.act({ ...a, text: v })}
            />
          </Box>
          <Button key={key} label={buttonLabel('Answer', key, pending)} onPress={() => hs.act(a)} />
        </Box>
        {resultLine(ui, key, pending)}
      </Box>
    )
  }

  if (n.reason === 'merge' && task) {
    const input = `note:${task.id}`
    const backInput = `back:${task.id}`
    // Neither carries its text: run() reads the input when the button is pressed.
    const approve: Action = { kind: 'approve', task: task.id }
    const sendBack: Action = { kind: 'send-back', task: task.id }
    // While Approve is in flight or has worked, Send back would race it: hide it.
    const approving = pending.busy.includes(actionKey(approve)) || !!pending.result[actionKey(approve)]?.ok
    if (task.approved) {
      return (
        <Box flexDirection="column">
          <Text bold wrap="truncate-end">{title}</Text>
          <Text color="success" wrap="wrap">
            {waitingFor(s, task.id).some(d => d.kind === 'merge.approved')
              ? 'Approved, waiting for the organiser session to pick it up'
              : 'Approved, waiting for the organiser to merge'}
          </Text>
          {resultLine(ui, actionKey(approve), pending)}
          {resultLine(ui, actionKey(sendBack), pending)}
        </Box>
      )
    }
    return (
      <Box flexDirection="column">
        <Box flexDirection="row" gap={1} justifyContent="space-between">
          <Text bold wrap="truncate-end">
            {title} ready to merge
          </Text>
          <Button
            key={actionKey(approve)}
            label={buttonLabel('Approve', actionKey(approve), pending)}
            variant="primary"
            onPress={() => hs.act(approve)}
          />
        </Box>
        <Input
          key={input}
          placeholder="note for Approve (optional)"
          onInput={(v: string) => hs.draft(input, v)}
          onSubmit={(v: string) => hs.draft(input, v)}
        />
        {!approving && (
        <Box flexDirection="row" gap={1}>
          <Button
            key={actionKey(sendBack)}
            plain
            label={buttonLabel('Send back', actionKey(sendBack), pending)}
            onPress={() => hs.act(sendBack)}
          />
          <Box flexGrow={1}>
            <Input
              key={backInput}
              placeholder="what's wrong? (optional)"
              onInput={(v: string) => hs.draft(backInput, v)}
              onSubmit={(v: string) => hs.draft(backInput, v)}
            />
          </Box>
        </Box>
        )}
        {resultLine(ui, actionKey(approve), pending)}
        {resultLine(ui, actionKey(sendBack), pending)}
      </Box>
    )
  }

  return (
    <Box flexDirection="row" gap={1} justifyContent="space-between">
      <Text wrap="truncate-end">{itemLine(n, s)}</Text>
      {n.task && <Button key={`open:${n.task}`} label="Open" onPress={() => hs.open(n.task as string)} />}
    </Box>
  )
}

function needsBox(ui: UI, s: ProjectState, pending: Pending, drafts: Record<string, string>, hs: Handlers) {
  const { Box, Text } = ui
  if (s.needs_you.length === 0) return null
  const { yours, organiser } = splitNeeds(s)

  return (
    <Box flexDirection="column" borderStyle="round" paddingX={1} gap={1}>
      {yours.length > 0 && (
        <Text bold color="warning">
          Needs you · {yours.length}
        </Text>
      )}
      {yours.map(n => needsItem(ui, n, s, pending, drafts, hs))}
      {organiser.map(n => (
        <Box key={`org:${itemKey(n)}`} flexDirection="column">
          <Text dimColor>with the organiser</Text>
          {needsItem(ui, n, s, pending, drafts, hs)}
        </Box>
      ))}
    </Box>
  )
}

/** A task's actions still waiting for a session (T17). */
function waitingFor(s: ProjectState, id: string): Delivery[] {
  return (s.deliveries ?? []).filter(d => d.task === id)
}

function ordinal(n: number): string {
  const tail = n % 100 > 10 && n % 100 < 14 ? 'th' : (['th', 'st', 'nd', 'rd'][n % 10] ?? 'th')
  return `${n}${tail}`
}

/** A task's stop gate in the live queue (T20): "gate running" or "gate queued, 2nd in line". */
function gateLine(ui: UI, s: ProjectState, id: string) {
  const { Text } = ui
  // hived lists running gates first.
  const g = (s.gates ?? []).find(x => x.task === id)
  if (!g) return null

  return g.state === 'running' ? (
    <Text color="success" wrap="truncate-end">
      gate running
    </Text>
  ) : (
    <Text color="warning" wrap="truncate-end">
      gate queued, {ordinal(g.position)} in line
    </Text>
  )
}

/** A requested start (T26): its Start button in the organiser session, and how the last try went. */
function startRow(ui: UI, t: TaskView, canStart: boolean, pending: Pending, hs: Handlers) {
  const { Box, Text, Button } = ui
  if (t.stage !== 'planned') return null
  const r = pending.result[startKey(t)]
  // With no request, only a refusal is worth a line.
  if (!t.start_requested && (!r || r.ok)) return null

  return (
    <Box flexDirection="column">
      {canStart && t.start_requested && (
        <Button
          key={`start:${t.id}`}
          variant={r?.ok ? undefined : 'primary'}
          label={r ? `Start ${t.id} again` : `Start ${t.id}`}
          onPress={() => hs.start([t.id], true)}
        />
      )}
      {/* Wrapped: a refusal is the app's own words, worth reading in full. */}
      {r && <Text color={r.ok ? 'success' : 'error'} wrap="wrap">{r.text}</Text>}
    </Box>
  )
}

/** "+2 files: a.rs, b.rs (why)": the files a task asked for while being built. */
function widenedLine(t: TaskView): string {
  const grants = t.widened ?? []
  const n = new Set(grants.flatMap(w => w.files)).size
  if (!n) return ''
  const what = grants.map(w => `${w.files.join(', ')} (${w.why})`).join('; ')

  return `+${n} file${n === 1 ? '' : 's'}: ${what}`
}

/** The board from hived: one column per stage in route order, empty stages left out. */
function columns(ui: UI, s: ProjectState, wide: boolean, now: number, organiser: boolean, pending: Pending, hs: Handlers) {
  const { Box, Text, Button } = ui
  const order = (st: string) => {
    const i = (STAGES as readonly string[]).indexOf(st)
    return i === -1 ? STAGES.length : i
  }
  const stages = [...new Set(s.tasks.map(t => t.stage))]
    .filter(st => st !== 'done')
    .sort((a, b) => order(a) - order(b))
  const done = s.tasks.filter(t => t.stage === 'done').length

  return (
    <Box flexDirection="column" gap={1}>
      <Box flexDirection={wide ? 'row' : 'column'} gap={1} flexWrap={wide ? 'wrap' : 'nowrap'}>
        {stages.map(stage => {
          const tasks = s.tasks.filter(t => t.stage === stage)
          return (
            <Box flexDirection="column" borderStyle="round" paddingX={1} flexGrow={wide ? 1 : 0} minWidth={wide ? 24 : undefined}>
              <Text bold>
                {cap(stage)} · {tasks.length}
              </Text>
              {tasks.map(t => (
                <Box flexDirection="column">
                  <Button key={`open:${t.id}`} plain label={`${t.id} ${t.title}`} onPress={() => hs.open(t.id)} />
                  <Text dimColor wrap="truncate-end">
                    {roleLevel(t)}
                  </Text>
                  {gateLine(ui, s, t.id)}
                  {widenedLine(t) && (
                    <Text dimColor wrap="wrap">
                      {widenedLine(t)}
                    </Text>
                  )}
                  {waitingFor(s, t.id).filter(d => !organiser || d.kind !== 'start.requested').map(d => (
                    <Text color="warning" wrap="wrap">
                      {waitingLine(d)}
                    </Text>
                  ))}
                  {startRow(ui, t, organiser && !s.paused, pending, hs)}
                  <Text dimColor wrap="truncate-end">
                    {[
                      t.ready ? 'ready' : '',
                      t.claim?.branch ?? t.owner ?? '',
                      t.stage === 'planned' && !t.ready && t.depends.length ? `after ${t.depends.join(', ')}` : '',
                      t.stage === 'blocked' && t.blocked_reason ? t.blocked_reason : '',
                      t.stage !== 'planned' ? since(t.stage_since, now) : '',
                    ]
                      .filter(Boolean)
                      .join(' · ') || ' '}
                  </Text>
                </Box>
              ))}
            </Box>
          )
        })}
      </Box>
      {done > 0 && <Text dimColor>Done · {done}</Text>}
    </Box>
  )
}

/** "conveyor on", naming the autonomy setting when it is looser than careful. */
function conveyorLine(autonomy: string | undefined, paused: boolean): string {
  const looser = autonomy && autonomy !== 'careful' ? ` · ${autonomy}` : ''

  return `conveyor on${looser}${paused ? ', paused' : ''}`
}

/** The pause switch (T14): a Pause button, or while paused a line saying so and a Resume button. */
function pauseRow(ui: UI, s: ProjectState, pending: Pending, hs: Handlers) {
  const { Box, Text, Button } = ui
  const p = s.paused
  const a: Action = p ? { kind: 'resume' } : { kind: 'pause' }
  const key = actionKey(a)

  return (
    <Box flexDirection="column">
      {s.conveyor?.on && <Text dimColor>{conveyorLine(s.conveyor.autonomy, !!p)}</Text>}
      <Box flexDirection="row" gap={1}>
        {p && (
          <Text color="warning" bold wrap="truncate-end">
            {`Paused${p.since ? ` since ${p.since.replace('T', ' ').replace(/:\d\dZ$/, '')}` : ''}: gates skip, nothing starts`}
          </Text>
        )}
        <Button key={key} label={buttonLabel(p ? 'Resume' : 'Pause', key, pending)} onPress={() => hs.act(a)} />
      </Box>
      {/* What the last press said: the opposite key, since the button has already flipped. */}
      {resultLine(ui, p ? 'pause' : 'resume', pending)}
      {resultLine(ui, key, pending)}
    </Box>
  )
}

/** Merge next, Start ready (n), Dashboard: organiser session only. */
function organiserRow(ui: UI, s: ProjectState, pending: Pending, hs: Handlers) {
  const { Box, Button } = ui
  const merges = s.needs_you.filter(n => n.reason === 'merge' && n.task)
  const firstMerge =
    merges.find(n => s.tasks.find(t => t.id === n.task)?.approved)?.task ?? merges[0]?.task ?? undefined
  const ready = s.paused ? [] : s.tasks.filter(t => t.ready).map(t => t.id)

  return (
    <Box flexDirection="column">
      <Box flexDirection="row" gap={1}>
        <Button
          key="org:merge"
          label={firstMerge ? `Merge ${firstMerge}` : 'Nothing to merge'}
          dimColor={!firstMerge}
          onPress={() => (firstMerge ? hs.mergeNext(firstMerge) : undefined)}
        />
        <Button
          key="org:start"
          label={ready.length ? `Start ready (${ready.length})` : s.paused ? 'Paused' : 'Nothing ready'}
          dimColor={ready.length === 0}
          onPress={() => (ready.length ? hs.start(ready) : undefined)}
        />
        <Button key="org:dash" plain label="Dashboard ↗" onPress={() => hs.dashboard()} />
      </Box>
      {resultLine(ui, 'org', pending)}
    </Box>
  )
}

export function boardView(
  ui: UI,
  lv: Live,
  pending: Pending,
  drafts: Record<string, string>,
  wide: boolean,
  now: number,
  hs: Handlers,
) {
  const { Box, Text } = ui
  const s = lv.state as ProjectState
  const mark = lv.mode === 'live' ? 'live ●' : lv.mode === 'polling' ? 'polling ○' : lv.mode

  return (
    <Box flexDirection="column" gap={1}>
      <Box flexDirection="row" justifyContent="space-between" gap={1}>
        <Text bold wrap="truncate-end">{liveStatusLine(s)}</Text>
        <Text dimColor>{mark}</Text>
      </Box>
      {pauseRow(ui, s, pending, hs)}
      {needsBox(ui, s, pending, drafts, hs)}
      {columns(ui, s, wide, now, lv.organiser, pending, hs)}
      {lv.organiser && organiserRow(ui, s, pending, hs)}
    </Box>
  )
}

function eventLine(e: HiveEvent): string {
  const d = (e.data ?? {}) as Record<string, unknown>
  const time = e.ts.replace('T', ' ').replace(/:\d\dZ$/, '')
  const who = e.agent ? ` · ${e.agent}` : ''
  let what = e.kind
  if (e.kind === 'task.stage') what = `${d.from ?? '?'} → ${d.to ?? '?'}${d.reason ? ` (${d.reason})` : ''}`
  else if (e.kind === 'task.claim') what = `claimed${d.branch ? ` on ${d.branch}` : ''}`
  else if (e.kind === 'task.tick') what = `ticked item ${d.item ?? ''}`
  else if (e.kind === 'task.files')
    what = d.unverified ? `${e.kind} (posted, not hived's own)` : Array.isArray(d.removed) ? `files taken back: ${d.removed.join(', ')}${d.why ? ` (${d.why})` : ''}` : `files added: ${Array.isArray(d.added) ? d.added.join(', ') : '?'}${d.why ? ` (${d.why})` : ''}`
  else if (e.kind === 'gate.run') what = `gate ${d.passed === false || d.ok === false ? 'failed' : 'ran'}`
  else if (e.kind === 'merge.approved') what = `merge approved${d.note ? `: ${d.note}` : ''}`
  else if ((e.kind === 'organiser.decided' || e.kind === 'decision.returned') && d.unverified) what = `${e.kind} (posted, not hived's own)`
  else if (e.kind === 'organiser.decided' && d.action === 'rate') {
    const note = d.asks ? `, always asks: ${d.asks}` : d.was ? ` (was ${d.was})` : ''
    what = `organiser rated it ${d.risk ?? '?'} risk${note}${d.reason ? `: ${d.reason}` : ''}`
  } else if (e.kind === 'organiser.decided') {
    const did = d.action === 'pass' ? 'passed it to you' : `decided (${d.action ?? '?'})`
    what = `organiser ${did}${d.reason ? `: ${d.reason}` : ''}`
  } else if (e.kind === 'decision.returned') what = `decision sent back (${d.action ?? '?'})${d.note ? `: ${d.note}` : ''}`

  return `${time}  ${what}${who}`
}

export function taskView(ui: UI, s: ProjectState, id: string, events: HiveEvent[], pending: Pending, now: number, hs: Handlers) {
  const { Box, Text, Button } = ui
  const t = s.tasks.find(x => x.id === id)
  if (!t) {
    return (
      <Box flexDirection="column" gap={1}>
        <Text>No task {id} on the board.</Text>
        <Button key="back" label="Back" onPress={() => hs.back()} />
      </Box>
    )
  }
  const release: Action = { kind: 'release', task: t.id }

  return (
    <Box flexDirection="column" gap={1}>
      <Box flexDirection="row" justifyContent="space-between" gap={1}>
        <Text bold wrap="truncate-end">
          {t.id} {t.title}
        </Text>
        <Button key="back" label="Back" onPress={() => hs.back()} />
      </Box>
      <Text dimColor wrap="wrap">
        {[cap(t.stage), since(t.stage_since, now), roleLevel(t), t.claim?.branch ?? t.owner ?? 'unclaimed']
          .filter(Boolean)
          .join(' · ')}
      </Text>
      {t.blocked_reason && <Text color="warning">blocked: {t.blocked_reason}</Text>}
      {gateLine(ui, s, t.id)}
      {widenedLine(t) && (
        <Text dimColor wrap="wrap">
          {widenedLine(t)}
        </Text>
      )}
      {waitingFor(s, t.id).map(d => (
        <Text color="warning" wrap="wrap">
          {waitingLine(d)}
        </Text>
      ))}
      <Box flexDirection="column" borderStyle="round" paddingX={1}>
        <Text bold>Done when</Text>
        {t.done_when.length === 0 && <Text dimColor>nothing listed</Text>}
        {t.done_when.map((c, i) => {
          const a: Action = { kind: 'tick', task: t.id, item: i + 1 }
          return (
            <Box flexDirection="row" gap={1} justifyContent="space-between">
              <Text wrap="wrap" dimColor={c.done}>
                {c.done ? '☑' : '☐'} {c.text}
              </Text>
              {!c.done && c.manual && (
                <Button key={actionKey(a)} label={buttonLabel('Tick', actionKey(a), pending)} onPress={() => hs.act(a)} />
              )}
            </Box>
          )
        })}
      </Box>
      {t.claim && (
        <Box flexDirection="column">
          <Box flexDirection="row" gap={1} justifyContent="space-between">
            <Text dimColor wrap="truncate-end">
              claimed by {t.claim.agent} on {t.claim.branch}
            </Text>
            <Button key={actionKey(release)} label={buttonLabel('Release', actionKey(release), pending)} onPress={() => hs.act(release)} />
          </Box>
          {resultLine(ui, actionKey(release), pending)}
        </Box>
      )}
      <Box flexDirection="column">
        <Text bold>Timeline</Text>
        {events.length === 0 && <Text dimColor>no events</Text>}
        {events.slice(-20).map(e => (
          <Text dimColor wrap="truncate-end">
            {eventLine(e)}
          </Text>
        ))}
      </Box>
    </Box>
  )
}

/** hived is down, reconnecting or doesn't know this folder: say so and how to fix it, with no board (the board lives only in hived). */
export function offlineView(ui: UI, lv: Live) {
  const { Box, Text } = ui
  const [head, hint] = offlineLines(lv)

  return (
    <Box flexDirection="column" gap={1}>
      <Text bold color="warning">{head}</Text>
      <Text dimColor>{hint}</Text>
    </Box>
  )
}

/** The headline and the what-to-do line for the pane with no hived state. */
export function offlineLines(lv: Live): [string, string] {
  if (lv.mode === 'no-project') {
    return [
      'hived has no project for this folder',
      "Run /hive:plan in this project's main checkout to make its board, or pin a project with /hive-connect <port> - <project>.",
    ]
  }
  if (lv.mode === 'starting') {
    return lv.note
      ? [lv.note, 'Waiting for hived to answer; the board comes back by itself.']
      : ['connecting to hived…', 'The board shows once hived answers.']
  }

  return [
    lv.note || 'hived not running',
    'hive keeps the board in hived. It starts with any Claude Code session that has the hive plugin on, or run `hived` in a terminal; this pane picks it up by itself.',
  ]
}

/** Ids of planned tasks the person asked to start (T13) that nobody has claimed yet, oldest ask first (hived's `start_requested`). */
export function startRequested(s: ProjectState): string[] {
  return s.tasks
    .filter(t => t.stage === 'planned' && t.start_requested)
    .map((t, i) => ({ id: t.id, at: t.start_requested as string, i }))
    .sort((a, b) => (a.at < b.at ? -1 : a.at > b.at ? 1 : a.i - b.i))
    .map(x => x.id)
}

/** The band's row: "hive · 2 need you · T4 ready to merge", plus "▶ T3 start requested" while one waits. */
export function bandText(s: ProjectState): string {
  const { yours } = splitNeeds(s)
  const n = yours.length
  const top = yours.find(x => x.reason === 'merge') ?? yours[0]
  const starts = startRequested(s)
  const start = starts.length === 0 ? '' : starts.length === 1 ? `▶ ${starts[0]} start requested` : `▶ start requested: ${starts.join(', ')}`
  const need = n === 0 && start ? '' : `${n} need${n === 1 ? 's' : ''} you${top ? ` · ${itemLine(top, s)}` : ''}`

  return ['hive', need, start].filter(Boolean).join(' · ')
}
