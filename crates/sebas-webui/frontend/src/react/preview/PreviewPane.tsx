import { useEffect, useState } from 'react'
import { Alert, Button, Spin } from 'antd'
import { api, errorText, type FsPreviewResponse } from '../../api/client.js'
import { renderMarkdown } from '../../components/markdown.js'
import { diffLines, type PreviewTarget } from '../../views/preview-model.js'
import styles from './preview.module.css'

export interface PreviewPaneProps {
  target: PreviewTarget
  onClose: () => void
  loadPreview?: (path: string, root?: string | null) => Promise<FsPreviewResponse>
}

function isMarkdown(path: string): boolean {
  return /\.(md|markdown)$/i.test(path)
}

function DiffView({ before, after }: { before: string; after: string }) {
  const lines = diffLines(before, after)
  if (lines.length === 0) return <p className={styles.empty}>没有可显示的差异</p>
  return (
    <pre className={styles.diff} data-testid="preview-diff">
      {lines.map((line, index) => (
        <span
          key={index}
          className={`${styles.diffLine} ${
            line.kind === 'add'
              ? styles.diffAdd
              : line.kind === 'remove'
                ? styles.diffRemove
                : styles.diffContext
          }`}
        >
          {line.kind === 'add' ? '+ ' : line.kind === 'remove' ? '- ' : '  '}
          {line.text}
          {'\n'}
        </span>
      ))}
    </pre>
  )
}

/**
 * File preview pane: right-hand split on desktop, full-screen overlay on narrow
 * screens (the caller owns the responsive container). File content is read
 * through the workspace-root bounded `/api/fs/preview` endpoint; edit calls can
 * instead render their before/after diff without a server round-trip.
 */
export function PreviewPane({ target, onClose, loadPreview = api.fsPreview }: PreviewPaneProps) {
  const [data, setData] = useState<FsPreviewResponse | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [reload, setReload] = useState(0)

  useEffect(() => {
    if (target.kind === 'diff' && target.diff !== undefined) {
      setData(null)
      setError(null)
      return
    }
    let cancelled = false
    setData(null)
    setError(null)
    loadPreview(target.path, target.root)
      .then((response) => {
        if (!cancelled) setData(response)
      })
      .catch((failure: unknown) => {
        if (!cancelled) setError(errorText(failure))
      })
    return () => {
      cancelled = true
    }
  }, [loadPreview, reload, target.diff, target.kind, target.path, target.root])

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent): void => {
      if (event.key === 'Escape') onClose()
    }
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [onClose])

  const diff = target.kind === 'diff' ? target.diff : undefined
  return (
    <aside className={styles.pane} data-testid="preview-pane" aria-label="文件预览">
      <header className={styles.head}>
        <span className={styles.name} title={target.path}>
          {target.title ?? target.path}
        </span>
        {diff === undefined ? (
          <Button size="small" aria-label="刷新预览" onClick={() => setReload((count) => count + 1)}>
            刷新
          </Button>
        ) : null}
        <Button size="small" aria-label="关闭预览" onClick={onClose}>
          关闭
        </Button>
      </header>
      <div className={styles.body}>
        {diff !== undefined ? (
          <DiffView before={diff.before} after={diff.after} />
        ) : error !== null ? (
          <Alert type="error" showIcon title={`预览失败：${error}`} role="alert" />
        ) : data === null ? (
          <Spin size="small" />
        ) : data.binary ? (
          <p className={styles.empty}>二进制文件无法预览：{data.name}</p>
        ) : data.text !== null ? (
          <>
            {isMarkdown(target.path) ? (
              <div
                className={styles.markdown}
                dangerouslySetInnerHTML={{ __html: renderMarkdown(data.text) }}
              />
            ) : (
              <pre className={styles.text} data-testid="preview-content">
                {data.text}
              </pre>
            )}
            {data.truncated ? (
              <p className={styles.notice} data-testid="preview-truncated">
                文件较大，仅显示前 256 KB（共 {data.size} 字节）
              </p>
            ) : null}
          </>
        ) : (
          <p className={styles.empty}>文件没有可显示的内容</p>
        )}
      </div>
    </aside>
  )
}
