## REMOVED Requirements

### Requirement: Native-backed sessions report lifecycle truth

**Reason**: 本 change 把内置执行体由 `native` 更名为 `sebas`，该要求的标题与全部五条 scenario 名都以 native 措辞表述，保留原名会与新措辞并存。语义本身不变，由下方 ADDED 的同名要求承接。

**Migration**: 无需迁移——同一执行体的生命周期真值语义原样保留，只把 native 措辞换成 sebas，见本文件 ADDED 的「Sebas-backed sessions report lifecycle truth」。

## ADDED Requirements

### Requirement: Sebas-backed sessions report lifecycle truth

A session driven by the sebas agent kernel SHALL advance the shared session-state vocabulary exactly like ACP-backed sessions do — through the same metadata channel, with status derivation remaining the single shared function. The sebas path SHALL publish, at minimum: the turn-in-flight truth while a sebas turn is streaming or parked on a pending permission request; the terminal transition when a turn settles (done for a completed turn, failed for an errored one); and the session title derived from the operator's first message. Consequences that MUST hold for every observer (rail status dot, history cards, active/dormant counters, composer control): a sebas session that finished a turn SHALL NOT present as queued or active; the top-level active/active-vs-dormant counts SHALL reflect sebas sessions truthfully; and a sebas session SHALL NOT remain unnamed («未命名会话») after its first message when ACP sessions in the same view are named.

#### Scenario: sebas turn reports in-flight while streaming

- **WHEN** a sebas session is streaming a turn (e.g. a long trickle scenario)
- **THEN** the session reports turn-in-flight truth on the shared channel
- **AND** the composer shows the stop affordance and the rail dot shows the working status

#### Scenario: sebas turn settles to done

- **WHEN** a sebas turn completes normally
- **THEN** the session's status advances to done on the rail and history cards
- **AND** the active/dormant counters no longer count it as active

#### Scenario: sebas turn settles to failed

- **WHEN** a sebas turn ends in an upstream error
- **THEN** the session's status advances to failed, not queued

#### Scenario: sebas session is named after the first message

- **WHEN** the operator sends the first message in a new sebas session
- **THEN** the rail and history present the session titled from that message, matching the ACP naming behavior

#### Scenario: counts include sebas sessions truthfully

- **WHEN** the history page renders with a mix of ACP and sebas sessions, of which some sebas turns have completed
- **THEN** the active and dormant counters agree with the per-session statuses shown on the same page
