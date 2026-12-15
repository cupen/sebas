import { describe, expect, it } from 'vitest'
import {
  LIVE_OUTPUT_SPEED_MIN_SPAN_MS,
  LIVE_OUTPUT_SPEED_WINDOW_MS,
  estimateOutputTokens,
  liveOutputSpeed,
} from './output-speed.js'

describe('estimateOutputTokens', () => {
  it('counts CJK glyphs as about one token and ASCII as about four chars per token', () => {
    expect(estimateOutputTokens('abcd')).toBe(1)
    expect(estimateOutputTokens('你好世界')).toBe(4)
    expect(estimateOutputTokens('hello 世界')).toBeCloseTo(3.5)
  })

  it('returns zero for empty text', () => {
    expect(estimateOutputTokens('')).toBe(0)
  })
})

describe('liveOutputSpeed', () => {
  it('computes tokens per second over the recent arrivals', () => {
    const now = 5_000
    expect(
      liveOutputSpeed(
        [
          { at: now - 500, tokens: 20 },
          { at: now - 100, tokens: 30 },
        ],
        now,
      ),
    ).toBe(100)
  })

  it('clamps the denominator so an initial burst is not unbounded', () => {
    const now = 1_000
    expect(liveOutputSpeed([{ at: now, tokens: 20 }], now)).toBe(
      Math.round((20 / LIVE_OUTPUT_SPEED_MIN_SPAN_MS) * 1000),
    )
  })

  it('drops samples outside the window and returns null when output stopped', () => {
    const now = 10_000
    expect(
      liveOutputSpeed([{ at: now - LIVE_OUTPUT_SPEED_WINDOW_MS - 1, tokens: 50 }], now),
    ).toBeNull()
  })
})
