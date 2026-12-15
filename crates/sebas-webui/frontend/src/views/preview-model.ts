/**
 * Workbench preview contracts (framework-agnostic): a preview opens either the
 * current file content or an edit's before/after diff. The layout owner adds
 * the project root/title when turning a tool request into a pane target.
 */

export interface PreviewDiff {
  before: string
  after: string
}

export type PreviewKind = 'file' | 'diff'

export interface PreviewRequest {
  path: string
  kind: PreviewKind
  diff?: PreviewDiff
}

export interface PreviewTarget extends PreviewRequest {
  /** Focused project directory for relative file targets (null = workspace root). */
  root?: string | null
  title?: string
}

export interface DiffLine {
  kind: 'context' | 'add' | 'remove'
  text: string
}

/** Above this cell count the LCS table is skipped to bound memory/CPU. */
export const DIFF_MAX_CELLS = 1_000_000

function splitLines(text: string): string[] {
  if (text === '') return []
  const lines = text.split('\n')
  if (lines[lines.length - 1] === '') lines.pop()
  return lines
}

/**
 * Line-level diff (LCS) for edit old/new snippets: unchanged lines become
 * context, removed lines `-`, added lines `+`. Oversized inputs degrade to a
 * full remove-then-add block instead of allocating a huge table.
 */
export function diffLines(before: string, after: string): DiffLine[] {
  const a = splitLines(before)
  const b = splitLines(after)
  const n = a.length
  const m = b.length
  if (n === 0) return b.map((text) => ({ kind: 'add', text }))
  if (m === 0) return a.map((text) => ({ kind: 'remove', text }))
  if (n * m > DIFF_MAX_CELLS) {
    return [
      ...a.map((text) => ({ kind: 'remove' as const, text })),
      ...b.map((text) => ({ kind: 'add' as const, text })),
    ]
  }
  const dp: number[][] = Array.from({ length: n + 1 }, () => new Array<number>(m + 1).fill(0))
  for (let i = n - 1; i >= 0; i -= 1) {
    for (let j = m - 1; j >= 0; j -= 1) {
      dp[i]![j] = a[i] === b[j] ? dp[i + 1]![j + 1]! + 1 : Math.max(dp[i + 1]![j]!, dp[i]![j + 1]!)
    }
  }
  const out: DiffLine[] = []
  let i = 0
  let j = 0
  while (i < n && j < m) {
    if (a[i] === b[j]) {
      out.push({ kind: 'context', text: a[i]! })
      i += 1
      j += 1
    } else if (dp[i + 1]![j]! >= dp[i]![j + 1]!) {
      out.push({ kind: 'remove', text: a[i]! })
      i += 1
    } else {
      out.push({ kind: 'add', text: b[j]! })
      j += 1
    }
  }
  while (i < n) {
    out.push({ kind: 'remove', text: a[i]! })
    i += 1
  }
  while (j < m) {
    out.push({ kind: 'add', text: b[j]! })
    j += 1
  }
  return out
}
