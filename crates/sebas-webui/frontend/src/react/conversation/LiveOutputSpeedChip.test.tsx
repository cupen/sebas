import { cleanup, render, screen } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { ConversationEntryView } from '../../api/client.js'
import { LiveOutputSpeedChip } from './LiveOutputSpeedChip.js'

afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
})

const T1 = 1_735_732_800

function entry(
  position: number,
  kind: 'prompt' | 'content',
  element_type: ConversationEntryView['element_type'],
  content: string,
): ConversationEntryView {
  return { position, kind, element_type, content, created_at_unix: T1 + position }
}

describe('LiveOutputSpeedChip', () => {
  it('shows an estimated rate while text streams and hides when the turn ends', () => {
    let now = 0
    vi.spyOn(performance, 'now').mockImplementation(() => now)
    const prompt = entry(0, 'prompt', 'markdown', 'question')
    const { rerender } = render(
      <LiveOutputSpeedChip sessionKey="s" entries={[prompt]} active={false} />,
    )
    expect(screen.queryByTestId('live-output-speed')).toBeNull()

    now = 1_000
    const streaming = [...[prompt], entry(1, 'content', 'markdown', 'hello world')]
    rerender(<LiveOutputSpeedChip sessionKey="s" entries={streaming} active />)
    // 11 ASCII chars / 4 = 2.75 tokens; min span 400ms → round(6.875) = 7.
    expect(screen.getByTestId('live-output-speed').textContent).toContain('≈ 7 tok/s')

    rerender(<LiveOutputSpeedChip sessionKey="s" entries={streaming} active={false} />)
    expect(screen.queryByTestId('live-output-speed')).toBeNull()
  })

  it('counts streamed thinking deltas as output and resets at a new prompt', () => {
    let now = 0
    vi.spyOn(performance, 'now').mockImplementation(() => now)
    const base = [entry(0, 'prompt', 'markdown', 'one')]
    const { rerender } = render(
      <LiveOutputSpeedChip sessionKey="s" entries={base} active={false} />,
    )
    now = 1_000
    const thinking = [...base, entry(1, 'content', 'thinking', '思考内容')]
    rerender(<LiveOutputSpeedChip sessionKey="s" entries={thinking} active />)
    expect(screen.getByTestId('live-output-speed').textContent).toContain('tok/s')

    now = 2_000
    const nextPrompt = [...thinking, entry(2, 'prompt', 'markdown', 'two')]
    rerender(<LiveOutputSpeedChip sessionKey="s" entries={nextPrompt} active />)
    expect(screen.queryByTestId('live-output-speed')).toBeNull()
  })
})
