// hive-panel: a read-only view of the session project's .hive/board.md, beside the chat.
// Design: hive/docs/components/panel-mod.md. Reads files only; never writes them.
import { atom, read, update } from 'claude-code'
import type { EngineInterface, Register } from 'claude-code'

import type { Snapshot } from '../types'
import {
  boardProject,
  lanes,
  openQuestions,
  parseBoard,
  readyIds,
  statusLine,
} from './board'

const PANE = 'hive-board'
const TITLE = 'hive'
const POLL_MS = 3000

const EMPTY: Snapshot = {
  project: '',
  hasBoard: false,
  tasks: [],
  questions: [],
  readAt: 0,
}
// Change the tag when Snapshot's fields change: it declines what an older version stored.
const snapshot = atom({ plugin: 'hive-panel', key: 'snapshot' } as const, EMPTY, {
  shape: 'snapshot-1',
})

async function readText($: EngineInterface, path: string): Promise<string | undefined> {
  try {
    return await $.fs.read(path)
  } catch {
    return undefined
  }
}

/** Reads the board and questions; updates the pane's value and the status line. */
async function refresh($: EngineInterface): Promise<void> {
  const root = await $.session.root()
  const board = await readText($, `${root}/.hive/board.md`)
  const questions = await readText($, `${root}/.hive/questions.md`)
  const tasks = board === undefined ? [] : parseBoard(board)
  const project = (board && boardProject(board)) || root.split('/').pop() || ''
  const next: Snapshot = {
    project,
    hasBoard: board !== undefined,
    tasks,
    questions: questions === undefined ? [] : openQuestions(questions, '.hive/questions.md'),
    readAt: Date.now(),
  }
  const prev = await read($, snapshot)
  const same =
    JSON.stringify({ ...prev, readAt: 0 }) === JSON.stringify({ ...next, readAt: 0 })
  if (!same) await update($, snapshot, () => next)
  const line = statusLine(project, tasks)
  $.ui.status(line === '' ? undefined : line)
}

export const register: Register = on => {
  on('session.start', async ($, e, next) => {
    const started = await next(e)
    await $.command.register({
      name: 'hive-board',
      description: "Show this project's hive board in a pane",
    })
    await refresh($)
    $.clock.every(POLL_MS, () => void refresh($).catch(() => undefined))
    // Open the pane by itself only where there is a board to show.
    if ((await read($, snapshot)).hasBoard) void $.ui.open({ id: PANE, title: TITLE })

    return started
  })

  on('command.run', { command: 'hive-board' }, async $ => {
    await refresh($)
    const { isPlaced } = await $.ui.open({ id: PANE, title: TITLE })

    return { text: isPlaced ? 'hive board opened.' : 'This app has no room for a pane here.' }
  })

  on('ui.render', { component: 'Pane', requestId: PANE }, async ($, e) => {
    const { Box, Text } = $.ui.resolve(e)
    const snap = await read($, snapshot)
    const wide = (e.props.bodyColumns ?? 40) >= 90

    if (!snap.hasBoard) {
      return (
        <Box flexDirection="column" gap={1}>
          <Text bold>No hive board here</Text>
          <Text dimColor>
            This project has no .hive/board.md. Run /hive:plan to make one.
          </Text>
        </Box>
      )
    }

    const ready = new Set(readyIds(snap.tasks))
    const columns = lanes(snap.tasks)
    const needsYou = snap.tasks.filter(t => t.status === 'needs-you')

    return (
      <Box flexDirection="column" gap={1}>
        <Text bold>{statusLine(snap.project, snap.tasks)}</Text>

        {needsYou.length + snap.questions.length > 0 && (
          <Box flexDirection="column" borderStyle="round" paddingX={1}>
            <Text bold color="warning">
              Needs you
            </Text>
            {needsYou.map(t => (
              <Text wrap="truncate-end">
                {t.id} {t.title}
                {t.manualOpen > 0 ? ` (${t.manualOpen} manual checks)` : ''}
              </Text>
            ))}
            {snap.questions.map(q => (
              <Text wrap="truncate-end">
                {q.id} {q.title}
              </Text>
            ))}
          </Box>
        )}

        <Box flexDirection={wide ? 'row' : 'column'} gap={1} flexWrap={wide ? 'wrap' : 'nowrap'}>
          {columns.map(lane => (
            <Box
              flexDirection="column"
              borderStyle="round"
              paddingX={1}
              flexGrow={wide ? 1 : 0}
              minWidth={wide ? 24 : undefined}
            >
              <Text bold>
                {lane.stage} · {lane.tasks.length}
              </Text>
              {lane.tasks.map(t => (
                <Box flexDirection="column">
                  <Text wrap="truncate-end">
                    {t.id} {t.title}
                  </Text>
                  <Text dimColor wrap="truncate-end">
                    {[
                      ready.has(t.id) ? 'ready' : '',
                      t.owner,
                      t.status === 'planned' && !ready.has(t.id) && t.depends.length
                        ? `after ${t.depends.join(', ')}`
                        : '',
                    ]
                      .filter(Boolean)
                      .join(' · ') || ' '}
                  </Text>
                </Box>
              ))}
            </Box>
          ))}
        </Box>
      </Box>
    )
  })
}
