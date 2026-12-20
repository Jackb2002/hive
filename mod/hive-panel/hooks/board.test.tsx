import { expect, test } from 'claude-code/testing'

import { lanes, openQuestions, parseBoard, readyIds, statusLine } from './board'

const BOARD = `# Board: kiln

## Rules
- Only T1 changes Cargo.lock.

## T1: Core contract
- status: done
- depends: none
- owner: t1-core
- files: crates/kiln-core/**
- done-when:
  - [x] it builds

## T2: Menu-bar host
- status: needs-you
- depends: T1
- owner: t2-host
- done-when:
  - [x] tests pass
  - [ ] Manual check: the icon shows
  - [ ] Manual check: Quit exits

## T3: Hotkeys
- status: planned
- depends: T2
- owner: none

## T5: Procmon sampler
- status: planned
- depends: T1
- owner: none
`

const QUESTIONS = `# Open questions

## Q1: Where do docs live?
- status: answered

## Q2: How many sessions?
- status: open
`

test('the board parses into tasks with their fields', () => {
  const tasks = parseBoard(BOARD)
  expect(tasks.map(t => t.id)).toEqual(['T1', 'T2', 'T3', 'T5'])
  expect(tasks[1]).toEqual({
    id: 'T2',
    title: 'Menu-bar host',
    status: 'needs-you',
    owner: 't2-host',
    depends: ['T1'],
    manualOpen: 2,
  })
  expect(tasks[2].owner).toBe('')
})

test('ready means planned with every dependency done', () => {
  expect(readyIds(parseBoard(BOARD))).toEqual(['T5'])
})

test('lanes follow the stage order and skip empty stages', () => {
  expect(lanes(parseBoard(BOARD)).map(l => l.stage)).toEqual([
    'planned',
    'needs-you',
    'done',
  ])
})

test('only open questions are listed', () => {
  expect(openQuestions(QUESTIONS, 'q.md')).toEqual([
    { id: 'Q2', title: 'How many sessions?', file: 'q.md' },
  ])
})

test('the status line counts what matters', () => {
  expect(statusLine('kiln', parseBoard(BOARD))).toBe('kiln · 1 needs you · 1 ready')
  expect(statusLine('kiln', [])).toBe('')
})

const PANE = {
  plugin: 'hive-panel',
  component: 'Pane',
  requestId: 'hive-board',
  props: {
    title: 'hive',
    isFocused: false,
    bodyColumns: 40,
    placement: 'dock',
    scroll: { offset: 0, bodyRows: 30 },
    view: {},
  },
} as const

// The v0 file view is now the offline fallback: seed the files snapshot, live stays offline.
test('offline, the pane draws board.md lanes and questions, on every surface', async ($, on) => {
  const tasks = parseBoard(BOARD)
  on('state.get', (_, e) => {
    if ((e as { key: string }).key === 'snapshot') {
      return {
        value: {
          value: {
            shape: 'snapshot-1',
            value: { project: 'kiln', hasBoard: true, tasks, questions: openQuestions(QUESTIONS, 'q.md'), readAt: 1 },
          },
          version: 1,
        },
      }
    }
    return { value: { value: null, version: 0 } } as never
  })

  for (const surface of ['terminal', 'desktop', 'vscode', 'mobile'] as const) {
    for (const bodyColumns of [40, 120]) {
      const ui = await $.ui.mount({ ...PANE, props: { ...PANE.props, bodyColumns }, surface })
      expect((await ui.find({ type: 'Text', text: /read-only/ }))?.text).toBe('hived not running · showing board.md, read-only')
      expect((await ui.find({ type: 'Text', text: /Q2/ }))?.text).toBe('Q2 How many sessions?')
      expect((await ui.find({ type: 'Text', text: /^planned/ }))?.text).toBe('planned · 2')
      await ui.unmount()
    }
  }
})

test('with no board the pane says how to make one', async $ => {
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  expect((await ui.find({ type: 'Text', text: /No .hive.board.md/ }))?.text).toBe('No .hive/board.md here either. Run /hive:plan to make one.')
  await ui.unmount()
})
