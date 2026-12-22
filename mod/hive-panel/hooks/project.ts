// Which hived project this session is in.
import type { EngineInterface } from 'claude-code'

import type { ProjectSummary } from '../types'

const trim = (p: string) => p.replace(/\/+$/, '')

/** A Windows path (`D:\\x`) with `/` between its parts and a lower-case drive; others unchanged. */
const slashed = (p: string) =>
  /^[A-Za-z]:[\\/]/.test(p) ? p[0]!.toLowerCase() + p.slice(1).replace(/\\/g, '/') : p

/**
 * `p` in one form for comparing, not for use as a path. A Windows path (a drive, a server share, or
 * either after `\\?\`) gets `/` and lower case, since Windows ignores case.
 */
function pathKey(p: string): string {
  if (!/^([A-Za-z]:[\\/]|\\\\|\/\/)/.test(p)) return trim(p)
  const s = p.replace(/\\/g, '/').toLowerCase()

  return trim(s.replace(/^\/\/\?\/unc\//, '//').replace(/^\/\/\?\//, ''))
}

/** Whether two paths name one folder, however each is written (`D:\x\` and `d:/X`). */
export function samePath(a: string, b: string): boolean {
  return pathKey(a) === pathKey(b)
}

/** The project whose `root` is the longest prefix of `folder` (whole path parts only). */
export function matchProject(projects: ProjectSummary[], folder: string): ProjectSummary | undefined {
  const f = pathKey(folder)
  let best: ProjectSummary | undefined
  for (const p of projects) {
    const r = pathKey(p.root)
    if (r === '' || !(f === r || f.startsWith(`${r}/`))) continue
    if (!best || r.length > pathKey(best.root).length) best = p
  }

  return best
}

/** `git rev-parse --git-common-dir` output → the main checkout's folder. */
export function mainCheckout(commonDir: string, cwd: string): string {
  let d = slashed(commonDir.trim())
  if (d === '') return ''
  if (!/^(\/|[a-z]:\/)/.test(d)) d = `${trim(slashed(cwd))}/${d}`

  return trim(d.replace(/\/\.git\/?$/, '').replace(/\/\.$/, ''))
}

/**
 * The session's hived project: by its root folder, else by the main checkout of the git
 * repository it is in (a worktree outside the main folder).
 */
export async function findProject(
  $: EngineInterface,
  projects: ProjectSummary[],
): Promise<{ project: ProjectSummary; main: string } | undefined> {
  const root = await $.session.root()
  const direct = matchProject(projects, root)
  let main = ''
  try {
    const r = await $.process.run(['git', 'rev-parse', '--git-common-dir'], {
      cwd: root,
      timeoutMs: 3000,
    })
    if (r.exitCode === 0) main = mainCheckout(r.stdout, root)
  } catch {
    // not a git folder
  }
  const project = direct ?? (main ? matchProject(projects, main) : undefined)

  return project ? { project, main: main || trim(project.root) } : undefined
}
