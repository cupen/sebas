## MODIFIED Requirements

### Requirement: Chat message counting

For each session the system SHALL maintain a monotonic count of session messages. A message is a run of operator-visible agent content in the transcript: contiguous `markdown` entries of one agent reply fold into ONE message, an `error` entry counts as one message on its own, and empty entries neither count nor interrupt a run. Operator prompts, `thinking` entries, and `tool` entries SHALL NOT increment the count. The count SHALL be present in the session list projection and SHALL reach connected clients carried inside the session update event itself (the `session.updated` frame SHALL include the session's current message count) — clients SHALL be able to update the badge from the frame alone, with the rail's periodic refresh remaining only as a fallback. Count-bearing updates SHALL arrive without a manual reload. (Note: the badge counts reply segments, while the unseen-turn seam counts turns — the two numbers are different units by design and need not be equal.)

The `session.updated` frame SHALL be the single source of truth for lifecycle semantics on the wire: its shape SHALL be `{ session_id, status_slug, turn_engaged, msg_count, pending }` with every key present on every frame — `status_slug` SHALL be one of `starting | queued | working | done | failed | waiting | dormant` (the projection of the session's mapping state, turn phase, and parked approvals into the operator-facing word), `turn_engaged` SHALL be a boolean present on every frame (no "only present when true" rule), `msg_count` SHALL be present on every frame, and `pending` SHALL be the current queue of pending submissions in delivery order. The legacy `status` string field is removed entirely; no backwards-compatibility key is kept, because the workbench ships as one process and the wire protocol carries no independent version. The backend emits such a frame on every FSM phase flip — entering Spawning, WORKING start, Finished→DONE, terminal Error→FAILED, parked-approval entry/exit, stall watchdog force-settle — so the wire carries an explicit lifecycle event at every boundary; the rail, the composer submit affordance, and any other surface SHALL consume these flips in real time rather than poll the detail endpoint or fall back to `status_slug === 'working'` string heuristics. The `session.created` frame SHALL carry the same complete field set as `session.updated` (initially `status_slug: "starting"`, `turn_engaged: true`, `msg_count: 0`, `pending: []`).

#### Scenario: an agent reply increments the count

- **WHEN** an agent completes a visible reply segment in a session
- **THEN** that session's message count increases by the number of visible reply segments produced, and connected clients observe the new value from the session update frame

#### Scenario: process noise does not increment the count

- **WHEN** a session produces thinking entries, tool calls, or tool results
- **THEN** the session's message count does not change

#### Scenario: the operator's own prompt does not increment the count

- **WHEN** the operator sends a message into a session
- **THEN** the session's message count does not change due to that prompt

#### Scenario: the frame carries the count

- **WHEN** a session's message count changes and a browser is connected
- **THEN** the next session update frame for that session carries the new count value, and the browser's rail badge reflects it without any additional fetch

#### Scenario: the frame carries the live turn fact

- **WHEN** a session enters or leaves a live turn, spawning window, or parked approval state while a browser is connected
- **THEN** the next session update frame for that session carries `turn_engaged: false` for the unoccupied case and `true` otherwise (the key is present on every frame — there is no "only present when true" rule), and the composer's submit affordance matches the engine truth without waiting for a detail refetch

#### Scenario: every lifecycle flip emits a frame

- **WHEN** a session transitions across any lifecycle boundary — Spawning inserted, first agent event flips the session to working, Finished flips to DONE, terminal Error flips to FAILED, a parked approval appears (Waiting), or the stall watchdog force-settles
- **THEN** the corresponding `session.updated` frame for that transition carries the new `status_slug` at the moment it flips, and the browser observes the boundary as a discrete event, not as the eventual result of the next HTTP poll
