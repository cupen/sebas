import { useEffect, useState } from 'react'
import { Alert, Form, Input, Modal, Select } from 'antd'
import { errorText, type BeadsIssue } from '../../api/client.js'
import { defaultTaskActions, type TaskActionApi, type TaskCreateInput } from './actions.js'

export interface TaskCreateModalProps {
  open: boolean
  projectId: string
  /** 可指派/可指定的评审人词表（已配置 agent kind）。 */
  agentIds: ReadonlySet<string>
  onClose: () => void
  onCreated: (issue: BeadsIssue) => void
  actions?: TaskActionApi
}

/**
 * 「新建任务」弹窗（agent-task-center 3.2 的产品入口）。
 *
 * 标题必填；描述、指派给、评审人可选。创建成功由父层 `store.upsert` 落位，
 * 不等 WS 回推——创建者立刻看到卡片，其他客户端仍靠 `task_updated` 收敛。
 */
export function TaskCreateModal({
  open,
  projectId,
  agentIds,
  onClose,
  onCreated,
  actions = defaultTaskActions,
}: TaskCreateModalProps) {
  const [title, setTitle] = useState('')
  const [description, setDescription] = useState('')
  const [assignee, setAssignee] = useState<string | null>(null)
  const [reviewer, setReviewer] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  // 每次打开重置草稿：上一次取消的输入不该带进下一次。
  useEffect(() => {
    if (!open) return
    setTitle('')
    setDescription('')
    setAssignee(null)
    setReviewer(null)
    setError(null)
    setBusy(false)
  }, [open])

  const options = [...agentIds].sort().map((id) => ({ value: id, label: id }))

  async function submit(): Promise<void> {
    if (busy) return
    const wanted = title.trim()
    if (wanted === '') {
      setError('标题必填')
      return
    }
    const trimmedDescription = description.trim()
    const input: TaskCreateInput = {
      title: wanted,
      description: trimmedDescription === '' ? null : trimmedDescription,
      assignee,
      reviewer,
    }
    setBusy(true)
    setError(null)
    try {
      onCreated(await actions.create(projectId, input))
    } catch (failure) {
      setError(errorText(failure))
    } finally {
      setBusy(false)
    }
  }

  return (
    <Modal
      open={open}
      title="新建任务"
      onCancel={onClose}
      onOk={() => void submit()}
      okText="创建"
      cancelText="取消"
      confirmLoading={busy}
      width={520}
    >
      <Form layout="vertical" onFinish={() => void submit()} data-testid="task-create-form">
        <Form.Item label="标题" required>
          <Input
            aria-label="标题"
            value={title}
            onChange={(event) => setTitle(event.target.value)}
            placeholder="一句话说明要做什么"
            autoFocus
          />
        </Form.Item>
        <Form.Item label="描述（可选）">
          <Input.TextArea
            aria-label="描述"
            value={description}
            onChange={(event) => setDescription(event.target.value)}
            rows={3}
            placeholder="支持 Markdown"
          />
        </Form.Item>
        <Form.Item label="指派给（可选）">
          <Select
            aria-label="指派给"
            value={assignee ?? undefined}
            onChange={(value) => setAssignee(value ?? null)}
            allowClear
            showSearch
            placeholder="不指定则进入未认领队列"
            options={options}
          />
        </Form.Item>
        <Form.Item label="评审人（可选）">
          <Select
            aria-label="评审人"
            value={reviewer ?? undefined}
            onChange={(value) => setReviewer(value ?? null)}
            allowClear
            showSearch
            placeholder="agent 关闭该任务时的授权人"
            options={options}
          />
        </Form.Item>
        {error !== null ? <Alert type="error" showIcon role="alert" title={error} /> : null}
      </Form>
    </Modal>
  )
}
