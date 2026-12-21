// The pane with no state from hived (T24): the board lives only in hived, so there is no
// read-only view from .hive/board.md any more, just what is wrong and how to fix it.
import { expect, test } from 'claude-code/testing'

import type { Live } from '../types'
import { EMPTY_LIVE } from './values'
import { offlineLines } from './views'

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

const live = (patch: Partial<Live>): Live => ({ ...EMPTY_LIVE, ...patch })

test('each state without hived says what is wrong and what to do', () => {
  expect(offlineLines(live({ mode: 'offline', note: 'hived not running' }))[0]).toBe('hived not running')
  expect(offlineLines(live({ mode: 'offline', note: '' }))[0]).toBe('hived not running')
  expect(offlineLines(live({ mode: 'offline', note: 'hived not running' }))[1]).toMatch(/run `hived` in a terminal/)
  expect(offlineLines(live({ mode: 'offline', note: 'hived not answering' }))[0]).toBe('hived not answering')
  expect(offlineLines(live({ mode: 'no-project' }))).toEqual([
    'hived has no project for this folder',
    "Run /hive:plan in this project's main checkout to make its board, or pin a project with /hive-connect <port> - <project>.",
  ])
  expect(offlineLines(live({ mode: 'starting', note: 'reconnecting…' }))[0]).toBe('reconnecting…')
  expect(offlineLines(live({ mode: 'starting' }))[0]).toBe('connecting to hived…')
  for (const lv of [live({ mode: 'offline' }), live({ mode: 'no-project' }), live({ mode: 'starting' })]) {
    expect(offlineLines(lv).join(' ')).not.toMatch(/board\.md|read-only/)
  }
})

// Seed the live value as the loop would leave it with hived down: offline, no state.
test('hived down: the pane says so on every surface, with no board and no buttons', async ($, on) => {
  on('state.get', (_, e) => {
    if ((e as { key: string }).key === 'live') {
      return {
        value: { value: { shape: 'live-1', value: live({ mode: 'offline', note: 'hived not running', project: 'kiln' }) }, version: 1 },
      }
    }
    return { value: { value: null, version: 0 } } as never
  })
  for (const surface of ['terminal', 'desktop', 'vscode', 'mobile'] as const) {
    for (const bodyColumns of [40, 120]) {
      const ui = await $.ui.mount({ ...PANE, props: { ...PANE.props, bodyColumns }, surface })
      expect((await ui.find({ type: 'Text', text: /^hived/ }))?.text).toBe('hived not running')
      expect((await ui.find({ type: 'Text', text: /hive plugin on/ }))?.text).toMatch(/run `hived` in a terminal/)
      expect(await ui.find({ type: 'Text', text: /read-only|board\.md/ })).toBeUndefined()
      expect(await ui.find({ type: 'Button' })).toBeUndefined()
      await ui.unmount()
    }
  }
})

test('before the loop has found hived the pane says it is connecting', async $ => {
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  expect((await ui.find({ type: 'Text', text: /^connecting/ }))?.text).toBe('connecting to hived…')
  expect(await ui.find({ type: 'Text', text: /board\.md/ })).toBeUndefined()
  await ui.unmount()
})
