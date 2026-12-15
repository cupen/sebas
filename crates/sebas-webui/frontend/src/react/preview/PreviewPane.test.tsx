import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { PreviewPane } from './PreviewPane.js'

afterEach(cleanup)

describe('PreviewPane', () => {
  it('loads and renders a text file, and closes via the button', async () => {
    const onClose = vi.fn()
    render(
      <PreviewPane
        target={{ path: 'src/main.rs', kind: 'file', root: '/work/demo' }}
        onClose={onClose}
        loadPreview={async () => ({
          path: '/work/demo/src/main.rs',
          name: 'main.rs',
          text: 'fn main() {}',
          size: 12,
          truncated: false,
          binary: false,
        })}
      />,
    )
    expect((await screen.findByTestId('preview-content')).textContent).toContain('fn main() {}')
    fireEvent.click(screen.getByRole('button', { name: '关闭预览' }))
    expect(onClose).toHaveBeenCalled()
  })

  it('states binary files and truncation honestly', async () => {
    const { rerender } = render(
      <PreviewPane
        target={{ path: 'image.png', kind: 'file', root: '/work/demo' }}
        onClose={() => {}}
        loadPreview={async () => ({
          path: '/work/demo/image.png',
          name: 'image.png',
          text: null,
          size: 4,
          truncated: false,
          binary: true,
        })}
      />,
    )
    expect(await screen.findByText(/二进制文件无法预览/)).toBeTruthy()

    rerender(
      <PreviewPane
        target={{ path: 'big.txt', kind: 'file', root: '/work/demo' }}
        onClose={() => {}}
        loadPreview={async () => ({
          path: '/work/demo/big.txt',
          name: 'big.txt',
          text: 'abc',
          size: 300_000,
          truncated: true,
          binary: false,
        })}
      />,
    )
    expect((await screen.findByTestId('preview-truncated')).textContent).toContain('256 KB')
  })
})

describe('PreviewPane diff and refresh', () => {
  it('renders an edit diff without fetching the file again', async () => {
    const loadPreview = vi.fn()
    render(
      <PreviewPane
        target={{
          path: 'src/a.ts',
          kind: 'diff',
          title: '修改：src/a.ts',
          diff: { before: 'old\nsame', after: 'new\nsame' },
        }}
        onClose={() => {}}
        loadPreview={loadPreview}
      />,
    )
    const diff = await screen.findByTestId('preview-diff')
    expect(diff.textContent).toContain('- old')
    expect(diff.textContent).toContain('+ new')
    expect(diff.textContent).toContain('  same')
    expect(loadPreview).not.toHaveBeenCalled()
  })

  it('refresh re-reads the current file', async () => {
    let loads = 0
    render(
      <PreviewPane
        target={{ path: 'a.txt', kind: 'file', root: '/work/demo' }}
        onClose={() => {}}
        loadPreview={async () => {
          loads += 1
          return {
            path: '/work/demo/a.txt',
            name: 'a.txt',
            text: `load ${loads}`,
            size: 6,
            truncated: false,
            binary: false,
          }
        }}
      />,
    )
    expect((await screen.findByTestId('preview-content')).textContent).toBe('load 1')
    fireEvent.click(screen.getByRole('button', { name: '刷新预览' }))
    expect((await screen.findByTestId('preview-content')).textContent).toBe('load 2')
  })
})
