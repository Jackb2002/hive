// Pure parsing of hive's Markdown files: no `$`, so tests can call it directly.
// Formats: hive/docs/board-format.md and hive/docs/components/roundup.md (questions).
import type { Question, Task } from '../types'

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

/** `# Board: <project>` → the project name, or '' when missing. */
export function boardProject(text: string): string {
  const m = /^#\s+Board:\s*(.+?)\s*$/m.exec(text)

  return m ? m[1] : ''
}

/** Each `## T<n>: title` section of the board, with its fields. */
export function parseBoard(text: string): Task[] {
  const tasks: Task[] = []
  const sections = text.split(/^(?=##\s+T\d+:)/m).slice(1)
  for (const s of sections) {
    const head = /^##\s+(T\d+):\s*(.*)$/m.exec(s)
    if (!head) continue
    const field = (name: string) => {
      const m = new RegExp(`^-\\s+${name}:\\s*(.*)$`, 'm').exec(s)

      return m ? m[1].trim() : ''
    }
    const depends = field('depends')
    tasks.push({
      id: head[1],
      title: head[2].trim(),
      status: field('status') || 'planned',
      owner: field('owner') === 'none' ? '' : field('owner'),
      depends:
        depends === '' || depends === 'none'
          ? []
          : depends.split(',').map(d => d.trim()).filter(Boolean),
      manualOpen: (s.match(/^\s*-\s+\[ \]\s+Manual check:/gm) ?? []).length,
    })
  }

  return tasks
}

/** Planned tasks whose dependencies are all done. */
export function readyIds(tasks: Task[]): string[] {
  const done = new Set(tasks.filter(t => t.status === 'done').map(t => t.id))

  return tasks
    .filter(t => t.status === 'planned' && t.depends.every(d => done.has(d)))
    .map(t => t.id)
}

/** Open `## Q<n>: title` sections of a questions file. */
export function openQuestions(text: string, file: string): Question[] {
  const out: Question[] = []
  for (const s of text.split(/^(?=##\s+Q\d+:)/m).slice(1)) {
    const head = /^##\s+(Q\d+):\s*(.*)$/m.exec(s)
    const status = /^-\s+status:\s*(\S+)/m.exec(s)
    if (head && status?.[1] === 'open') {
      out.push({ id: head[1], title: head[2].trim(), file })
    }
  }

  return out
}

/** Tasks grouped by stage in route order, empty stages left out. */
export function lanes(tasks: Task[]): { stage: string; tasks: Task[] }[] {
  const order = (s: string) => {
    const i = (STAGES as readonly string[]).indexOf(s)

    return i === -1 ? STAGES.length : i
  }
  const stages = [...new Set(tasks.map(t => t.status))].sort(
    (a, b) => order(a) - order(b),
  )

  return stages.map(stage => ({
    stage,
    tasks: tasks.filter(t => t.status === stage),
  }))
}

/** "kiln · 2 building · 1 needs you", or '' with no board. */
export function statusLine(project: string, tasks: Task[]): string {
  if (tasks.length === 0) return ''
  const count = (s: string) => tasks.filter(t => t.status === s).length
  const parts = [project || 'hive']
  const building = count('building') + count('verifying')
  if (building) parts.push(`${building} building`)
  if (count('review')) parts.push(`${count('review')} in review`)
  if (count('needs-you')) parts.push(`${count('needs-you')} needs you`)
  const ready = readyIds(tasks).length
  if (ready) parts.push(`${ready} ready`)
  if (parts.length === 1) parts.push(`${count('done')}/${tasks.length} done`)

  return parts.join(' · ')
}
