// Initial values of the pane's state. Each file that reads or writes a value declares its own
// atom for it (validate reads atoms only from a const in the same file), all with these values
// and the same shape tags: change a tag when its type changes, so an older stored value is declined.
import type { Connect, Live, Pending, Snapshot, View } from '../types'

export const EMPTY_LIVE: Live = {
  mode: 'starting',
  project: '',
  state: null,
  lastEvent: 0,
  note: '',
  main: '',
  organiser: false,
  at: 0,
}

export const EMPTY_FILES: Snapshot = { project: '', hasBoard: false, tasks: [], questions: [], readAt: 0 }

export const BOARD_VIEW: View = { screen: 'board' }

export const NO_PENDING: Pending = { busy: [], result: {} }

export const NO_DRAFTS: Record<string, string> = {}

export const NO_CONNECT: Connect = { port: 0, tokenFile: '', project: '', organiser: 'auto' }

export const NO_SEEN: string[] = []
