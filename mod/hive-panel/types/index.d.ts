export type Task = {
  id: string
  title: string
  status: string
  owner: string
  depends: string[]
  manualOpen: number
}

export type Question = { id: string; title: string; file: string }

export type Snapshot = {
  project: string
  hasBoard: boolean
  tasks: Task[]
  questions: Question[]
  readAt: number
}

declare module 'claude-code' {
  interface PluginState {
    'hive-panel': { snapshot: Shaped<Snapshot> }
  }
}
