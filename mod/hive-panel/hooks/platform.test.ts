// What differs between systems: opening the browser, and knowing the main checkout on Windows.
import { expect, mock, test } from 'claude-code/testing'

import { samePath } from './project'

const URL = 'http://127.0.0.1:7473'

for (const [system, env, kernel, command] of [
  ['Windows', { OS: 'Windows_NT' }, '', ['rundll32', 'url.dll,FileProtocolHandler', URL]],
  ['macOS', {}, 'Darwin\n', ['open', URL]],
  ['Linux', {}, 'Linux\n', ['xdg-open', URL]],
] as const) {
  test(`/hive-dashboard opens the browser on ${system}`, async ($, on) => {
    const ran: string[][] = []
    mock.env(on, { ...env })
    on('process.run', (_, e) => {
      ran.push([...e.argv])
      return { value: { exitCode: 0, stdout: e.argv[0] === 'uname' ? kernel : '', stderr: '' } }
    })
    const r = await $.command.run({ command: 'hive-dashboard', args: '' })
    expect(r?.text).toBe(`Opened ${URL}`)
    // Windows is known from `$OS`; elsewhere `uname` is asked first.
    expect(ran).toEqual(system === 'Windows' ? [[...command]] : [['uname', '-s'], [...command]])
  })
}

test('/hive-dashboard gives the address when there is no opener', async ($, on) => {
  mock.env(on, {})
  on('process.run', (_, e) => {
    if (e.argv[0] !== 'uname') throw new Error('not found')
    return { value: { exitCode: 0, stdout: 'Linux\n', stderr: '' } }
  })
  const r = await $.command.run({ command: 'hive-dashboard', args: '' })
  expect(r?.text).toContain(`Couldn't open ${URL}`)
})

test('one Windows folder written two ways is one folder', () => {
  expect(samePath('D:\\code\\kiln\\', 'd:/code/kiln')).toBe(true)
  expect(samePath('/Users/me/kiln/', '/Users/me/kiln')).toBe(true)
  expect(samePath('D:\\code\\kiln', 'd:/code/kiln-docs')).toBe(false)
})
