import { useEffect, useRef, useState } from 'react'
import { Tag } from 'antd'
import type { ConversationEntryView } from '../../api/client.js'
import {
  LIVE_OUTPUT_SPEED_TICK_MS,
  LIVE_OUTPUT_SPEED_WINDOW_MS,
  estimateOutputTokens,
  liveOutputSpeed,
  type OutputSpeedSample,
} from '../../views/output-speed.js'

export interface LiveOutputSpeedChipProps {
  sessionKey: string
  entries: readonly ConversationEntryView[]
  /** The focused session's engine fact: a turn is currently engaged. */
  active: boolean
}

interface SpeedTracker {
  key: string
  /** Highest transcript position already observed for this session. */
  cursor: number
  samples: OutputSpeedSample[]
}

/**
 * Show the current streaming output pace (e.g. `≈ 100 tok/s`) in the composer
 * bar. New markdown/thinking entries arriving while the turn is engaged feed a
 * short arrival-time window; the chip hides when the turn ends or output has
 * been quiet for the whole window.
 */
export function LiveOutputSpeedChip({
  sessionKey,
  entries,
  active,
}: LiveOutputSpeedChipProps) {
  const tracker = useRef<SpeedTracker>({ key: '', cursor: -1, samples: [] })
  const [speed, setSpeed] = useState<number | null>(null)

  useEffect(() => {
    const state = tracker.current
    const maxPosition = entries.reduce((max, entry) => Math.max(max, entry.position), -1)
    if (state.key !== sessionKey) {
      state.key = sessionKey
      state.cursor = maxPosition
      state.samples = []
      setSpeed(null)
      return
    }
    if (!active) {
      state.cursor = maxPosition
      state.samples = []
      setSpeed(null)
      return
    }
    if (state.cursor < 0) {
      state.cursor = maxPosition
      setSpeed(null)
      return
    }
    const fresh = entries
      .filter((entry) => entry.position > state.cursor)
      .sort((a, b) => a.position - b.position)
    if (fresh.length === 0) return
    const now = performance.now()
    state.samples = state.samples.filter((sample) => sample.at >= now - LIVE_OUTPUT_SPEED_WINDOW_MS)
    for (const entry of fresh) {
      if (entry.kind === 'prompt') {
        state.samples = []
        continue
      }
      if (
        (entry.element_type === 'markdown' || entry.element_type === 'thinking') &&
        entry.content
      ) {
        const tokens = estimateOutputTokens(entry.content)
        if (tokens > 0) state.samples.push({ at: now, tokens })
      }
    }
    state.cursor = Math.max(state.cursor, ...fresh.map((entry) => entry.position))
    setSpeed(liveOutputSpeed(state.samples, now))
  }, [entries, active, sessionKey])

  useEffect(() => {
    if (!active) return
    const timer = window.setInterval(() => {
      const state = tracker.current
      const now = performance.now()
      state.samples = state.samples.filter((sample) => sample.at >= now - LIVE_OUTPUT_SPEED_WINDOW_MS)
      setSpeed(liveOutputSpeed(state.samples, now))
    }, LIVE_OUTPUT_SPEED_TICK_MS)
    return () => window.clearInterval(timer)
  }, [active])

  if (!active || speed === null || speed <= 0) return null
  return (
    <Tag data-testid="live-output-speed" title="按流式输出增量估算（近 2 秒窗口）">
      ≈ {speed} tok/s
    </Tag>
  )
}
