// Edge cases for what differs between systems: the browser command, same-folder checks for
// paths written several ways, and /hive-dashboard when opening the browser fails.
import { expect, mock, test } from 'claude-code/testing'

import { browserCommand } from './api'
import { samePath } from './project'

const URL = 'http://127.0.0.1:7473'

test('browserCommand: Windows is known from OS whatever uname says', () => {
  expect(browserCommand('Windows_NT', 'Darwin', URL)).toEqual(['rundll32', 'url.dll,FileProtocolHandler', URL])
  expect(browserCommand('Windows_NT', '', URL)[0]).toBe('rundll32')
})

test('browserCommand: macOS and other systems', () => {
  expect(browserCommand(undefined, 'Darwin', URL)).toEqual(['open', URL])
  expect(browserCommand(undefined, 'Linux', URL)).toEqual(['xdg-open', URL])
  expect(browserCommand(undefined, 'FreeBSD', URL)).toEqual(['xdg-open', URL])
  // Nothing known (uname gave nothing): the Linux opener, not a crash.
  expect(browserCommand(undefined, '', URL)).toEqual(['xdg-open', URL])
})

test('browserCommand: OS is matched exactly, and a URL with shell characters stays one argument', () => {
  expect(browserCommand('windows_nt', 'Linux', URL)[0]).toBe('xdg-open')
  const odd = 'http://127.0.0.1:7473/?a=1&b=2 c;d$(x)'
  const cmd = browserCommand(undefined, 'Darwin', odd)
  expect(cmd).toEqual(['open', odd])
  expect(browserCommand('Windows_NT', '', odd).at(-1)).toBe(odd)
})

test('samePath: one folder written two ways is one folder', () => {
  expect(samePath('D:\\code\\kiln\\', 'd:/code/kiln')).toBe(true)
  expect(samePath('D:\\code\\kiln//', 'D:/code/kiln')).toBe(true)
  expect(samePath('/Users/me/kiln/', '/Users/me/kiln')).toBe(true)
  expect(samePath('/Users/me/kiln', '/Users/me/Kiln')).toBe(false)
  expect(samePath('D:\\code\\kiln', 'd:/code/kiln-docs')).toBe(false)
  expect(samePath('D:\\code\\kiln', 'D:\\code\\kiln\\docs')).toBe(false)
})

// Expected to fail today: a Windows folder is the same folder whatever the case of its names,
// and a UNC or verbatim (\\?\) spelling of it is still the same folder.
test('samePath: Windows folder names differ only in case, and that is the same folder', () => {
  expect(samePath('D:\\Code\\Kiln', 'd:/code/kiln')).toBe(true)
})

test('samePath: a UNC path and its // spelling are the same folder', () => {
  expect(samePath('\\\\server\\share\\kiln', '//server/share/kiln')).toBe(true)
})

test('samePath: the verbatim \\\\?\\ form is the same folder as the plain one', () => {
  expect(samePath('\\\\?\\D:\\code\\kiln', 'D:\\code\\kiln')).toBe(true)
})

test('/hive-dashboard says so when the opener program fails to run', async ($, on) => {
  mock.env(on, {})
  on('process.run', (_, e) => {
    if (e.argv[0] === 'uname') return { value: { exitCode: 0, stdout: 'Linux\n', stderr: '' } }
    throw new Error('spawn xdg-open ENOENT')
  })
  const r = await $.command.run({ command: 'hive-dashboard', args: '' })
  expect(r?.text).toContain(`Couldn't open http://127.0.0.1:7473`)
})

test('/hive-dashboard gives the opener error when it exits non-zero', async ($, on) => {
  mock.env(on, { OS: 'Windows_NT' })
  on('process.run', () => ({ value: { exitCode: 1, stdout: '', stderr: '  no handler for https  \n' } }))
  const r = await $.command.run({ command: 'hive-dashboard', args: '' })
  expect(r?.text).toBe(`Couldn't open http://127.0.0.1:7473: no handler for https`)
})

test('/hive-dashboard on Windows runs rundll32 without asking uname', async ($, on) => {
  mock.env(on, { OS: 'Windows_NT' })
  const ran: string[][] = []
  on('process.run', (_, e) => {
    ran.push([...e.argv])
    return { value: { exitCode: 0, stdout: '', stderr: '' } }
  })
  await $.command.run({ command: 'hive-dashboard', args: '' })
  expect(ran).toEqual([['rundll32', 'url.dll,FileProtocolHandler', URL]])
})
