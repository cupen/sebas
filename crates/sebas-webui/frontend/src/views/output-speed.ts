/**
 * Live output-speed estimate for the focused conversation.
 *
 * The engine reports exact token usage only at the end of a turn, so while
 * text/thinking deltas are streaming the frontend derives an estimate from
 * the received output text: CJK glyphs count as roughly one token each and
 * other characters as roughly four characters per token. The rate is measured
 * over a short sliding window of arrival times so the chip reflects the
 * current generation pace rather than the whole-turn average.
 */

/** Sliding window used for the live rate. */
export const LIVE_OUTPUT_SPEED_WINDOW_MS = 2_000
/** Minimum elapsed span so the first small delta cannot produce an absurd rate. */
export const LIVE_OUTPUT_SPEED_MIN_SPAN_MS = 400
/** UI refresh cadence while a turn is streaming. */
export const LIVE_OUTPUT_SPEED_TICK_MS = 250

export interface OutputSpeedSample {
  /** Monotonic arrival time in milliseconds (`performance.now()`). */
  at: number
  /** Estimated output tokens in the sample. */
  tokens: number
}

function isCjk(codePoint: number): boolean {
  return (
    (codePoint >= 0x3000 && codePoint <= 0x30ff) ||
    (codePoint >= 0x3400 && codePoint <= 0x4dbf) ||
    (codePoint >= 0x4e00 && codePoint <= 0x9fff) ||
    (codePoint >= 0xac00 && codePoint <= 0xd7af) ||
    (codePoint >= 0xf900 && codePoint <= 0xfaff) ||
    (codePoint >= 0x20000 && codePoint <= 0x2fa1f)
  )
}

/** Rough token count for streaming output text (CJK ≈ 1/char, others ≈ 4 chars/token). */
export function estimateOutputTokens(text: string): number {
  let tokens = 0
  for (const char of text) {
    const codePoint = char.codePointAt(0) ?? 0
    tokens += isCjk(codePoint) ? 1 : 0.25
  }
  return tokens
}

/**
 * Tokens per second over the recent window, or `null` when no output arrived
 * inside the window. The denominator is clamped to a short minimum span so a
 * burst of early deltas does not report an unbounded rate.
 */
export function liveOutputSpeed(samples: readonly OutputSpeedSample[], now: number): number | null {
  const cutoff = now - LIVE_OUTPUT_SPEED_WINDOW_MS
  let tokens = 0
  let oldest = Number.POSITIVE_INFINITY
  for (const sample of samples) {
    if (sample.at < cutoff) continue
    tokens += sample.tokens
    if (sample.at < oldest) oldest = sample.at
  }
  if (tokens <= 0 || !Number.isFinite(oldest)) return null
  const span = Math.max(now - oldest, LIVE_OUTPUT_SPEED_MIN_SPAN_MS)
  return Math.round((tokens / span) * 1000)
}
