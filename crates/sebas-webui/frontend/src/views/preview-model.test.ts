import { describe, expect, it } from 'vitest'
import { diffLines } from './preview-model.js'

describe('diffLines', () => {
  it('marks unchanged lines as context and changed lines as remove/add', () => {
    expect(diffLines('a\nb\nc', 'a\nB\nc')).toEqual([
      { kind: 'context', text: 'a' },
      { kind: 'remove', text: 'b' },
      { kind: 'add', text: 'B' },
      { kind: 'context', text: 'c' },
    ])
  })

  it('handles pure additions, pure removals and identical snippets', () => {
    expect(diffLines('', 'one\ntwo')).toEqual([
      { kind: 'add', text: 'one' },
      { kind: 'add', text: 'two' },
    ])
    expect(diffLines('one\ntwo', '')).toEqual([
      { kind: 'remove', text: 'one' },
      { kind: 'remove', text: 'two' },
    ])
    expect(diffLines('same', 'same')).toEqual([{ kind: 'context', text: 'same' }])
    expect(diffLines('', '')).toEqual([])
  })
})
