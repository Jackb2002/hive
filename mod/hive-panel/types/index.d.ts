// v2 (hived): the shapes hived's HTTP API answers (hived/src/http.rs, tools.rs, model.rs).
export type CheckItem = { text: string; done: boolean; manual: boolean }

export type Claim = {
  agent: string
  level: string
  branch: string
  session: string | null
  since: string
}

export type TaskView = {
  id: string
  title: string
  stage: string
  depends: string[]
  owner: string | null
  files: string[]
  spec: string
  done_when: CheckItem[]
  role?: string | null
  ready: boolean
  claim: Claim | null
  stage_since: string
  blocked_reason: string | null
  approved?: boolean
  /** Planned and the person asked to start it (T13): when. Cleared by a claim or any stage change. */
  start_requested?: string | null
  /** Set once hive or the person rates it. Absent from an older hived. */
  risk?: 'low' | 'medium' | 'high' | null
  /** Why that level, and who gave it (T37). */
  risk_reason?: string
  risk_by?: 'you' | 'hive'
  /** Why it asks the person whatever the autonomy setting. */
  asks?: string
  /** Files added while it was being built (`widen_files`), oldest first; absent when none. */
  widened?: { files: string[]; why: string; ts: string }[]
}

export type HiveQuestion = {
  id: string
  text: string
  task: string | null
  status: string
  answer: string | null
  raised_at: string
}

export type NeedsYouItem = {
  reason: string
  task: string | null
  question: string | null
  detail: string
  since: string
}

export type HiveEvent = {
  id?: number
  ts: string
  project: string
  kind: string
  task?: string
  agent?: string
  level?: string
  data?: unknown
}

export type ProjectSummary = {
  name: string
  root: string
  needs_you: number
}

/** A stop gate running or queued (T20), from hived's `gates`; `task` when a claim is on its branch. */
export type Gate = {
  branch?: string
  agent?: string
  state: 'waiting' | 'running'
  /** Place in the machine's line, from 1; 0 while running. */
  position: number
  task?: string
}

export type ProjectState = {
  name: string
  root: string
  tasks: TaskView[]
  needs_you: NeedsYouItem[]
  open_questions: HiveQuestion[]
  /** Set while the project is paused (T14): the stop gates skip, build and organise start nothing. */
  paused?: { since: string; by: string } | null
  /** Actions waiting for a session to take them (T17); absent from an older hived. */
  deliveries?: Delivery[]
  /** Present while a stop gate of this project runs or is queued (T20); running ones first. */
  gates?: Gate[]
  /** Conveyor mode: present while it is on or has decisions to show. */
  conveyor?: {
    on: boolean
    /** Needs-you items the organiser has first, by question id (else task id). */
    with_organiser?: string[]
    /** Which risk levels run unasked (T37), while on; absent from an older hived. */
    autonomy?: 'careful' | 'balanced' | 'hands-off'
    /** Task id → why it is the person's, where its rating doesn't say; absent when empty. */
    yours?: Record<string, string>
  }
}

/** An action the person took that a session hasn't taken yet (hived's `Delivery`, T17). */
export type Delivery = {
  event: number
  kind: string
  task?: string | null
  question?: string | null
  to: { session?: string | null; organiser: boolean }
  text: string
  since: string
  gone: boolean
}

/** Where the pane's data comes from right now. */
export type Mode = 'starting' | 'live' | 'polling' | 'offline' | 'no-project'

/** The pane's live value: hived's snapshot of this session's project. */
export type Live = {
  mode: Mode
  /** hived's project name, '' until matched. */
  project: string
  state: ProjectState | null
  /** Last stream event id seen, the `after=` of the next reconnect. */
  lastEvent: number
  /** Why it is offline or polling, one line. */
  note: string
  /** The project's main checkout folder (hived's root for the project). */
  main: string
  /** This session is the project's organiser: band, toasts, organiser buttons. */
  organiser: boolean
  at: number
}

/** Which screen the pane shows. */
export type View = { screen: 'board' } | { screen: 'task'; id: string; events: HiveEvent[] }

/** Actions in flight, by key (`approve:T4`), and the last result line per key. */
export type Pending = { busy: string[]; result: Record<string, { ok: boolean; text: string }> }

/** Settings this session overrides with /hive-connect. */
export type Connect = {
  port: number
  tokenFile: string
  /** Pin this session to a hived project by name ('' = match by folder). */
  project: string
  /** Band, toasts and organiser buttons: by title/folder (auto), or forced on/off. */
  organiser: 'auto' | 'on' | 'off'
}

declare module 'claude-code' {
  interface PluginState {
    'hive-panel': {
      live: Shaped<Live>
      view: Shaped<View>
      pending: Shaped<Pending>
      drafts: Shaped<Record<string, string>>
      connect: Shaped<Connect>
      seen: Shaped<string[]>
    }
  }
}
