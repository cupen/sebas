import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { BeadsIssue } from '../../api/client.js'
import { TaskCreateModal } from './TaskCreateModal.js'
import type { TaskActionApi } from './actions.js'

afterEach(cleanup)

const created: BeadsIssue = { id: 'bd-new', title: '新任务', status: 'open', labels: [] }

function seam(create: TaskActionApi['create']) {
  return { create } as unknown as TaskActionApi
}

describe('TaskCreateModal', () => {
  it('creates a task with trimmed fields and reports it upward', async () => {
    const create = vi.fn(async () => created)
    const onCreated = vi.fn()
    render(
      <TaskCreateModal
        open
        projectId="p1"
        agentIds={new Set(['claude'])}
        onClose={() => {}}
        onCreated={onCreated}
        actions={seam(create)}
      />,
    )
    fireEvent.change(screen.getByLabelText('标题'), { target: { value: '  新任务  ' } })
    fireEvent.change(screen.getByLabelText('描述'), { target: { value: '  细节  ' } })
    fireEvent.click(screen.getByRole('button', { name: '创 建' }))
    await waitFor(() =>
      expect(create).toHaveBeenCalledWith('p1', {
        title: '新任务',
        description: '细节',
        assignee: null,
        reviewer: null,
      }),
    )
    expect(onCreated).toHaveBeenCalledWith(created)
  })

  it('rejects an empty title without calling the API', async () => {
    const create = vi.fn(async () => created)
    render(
      <TaskCreateModal
        open
        projectId="p1"
        agentIds={new Set()}
        onClose={() => {}}
        onCreated={() => {}}
        actions={seam(create)}
      />,
    )
    fireEvent.click(screen.getByRole('button', { name: '创 建' }))
    expect(await screen.findByRole('alert')).toBeTruthy()
    expect(screen.getByRole('alert').textContent).toContain('标题必填')
    expect(create).not.toHaveBeenCalled()
  })

  it('renders the backend rejection inline', async () => {
    const create = vi.fn(async () => {
      throw new Error('HTTP 400: 未知的 assignee: ghost')
    })
    render(
      <TaskCreateModal
        open
        projectId="p1"
        agentIds={new Set()}
        onClose={() => {}}
        onCreated={() => {}}
        actions={seam(create)}
      />,
    )
    fireEvent.change(screen.getByLabelText('标题'), { target: { value: 'x' } })
    fireEvent.click(screen.getByRole('button', { name: '创 建' }))
    expect(await screen.findByRole('alert')).toBeTruthy()
    expect(screen.getByRole('alert').textContent).toContain('未知的 assignee')
  })
})
