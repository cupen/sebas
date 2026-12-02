## MODIFIED Requirements

### Requirement: Neutral channel key

The core SHALL identify every session with a channel-neutral `ChannelKey` carrying a channel name and a channel-specific opaque reference. The core SHALL NOT treat any concrete channel's id shape (e.g. Feishu `chat_id`/`thread_id`) as a first-class domain concept. The `ChannelKey` SHALL remain the sole session addressing primitive: a session is created, addressed, and re-addressed (messages, detail, events) by its key, whatever surface it came from.

#### Scenario: sessions are addressed by channel key

- **WHEN** a session is created from the workbench under channel `web` with key `w1`
- **THEN** the core addresses that session by a `ChannelKey` combining `web` and `w1`
- **AND** every later interaction with that session (message, detail, events) addresses it by that key

#### Scenario: two channels share one core

- **WHEN** two sessions exist under two different channel keys
- **THEN** both are visible in the same snapshot, each addressed by its own channel key
- **AND** no event or submission for one is delivered under the other's key

## REMOVED Requirements

### Requirement: Neutral inbound events

**Reason**: The channel-neutral inbound event model existed so IM frontends could dispatch concrete channel events (text, media, button callback, form callback); the Feishu/IM channel moved to a later phase, and the only inbound surface left is the workbench, which submits distilled session requests directly.

**Migration**: Session interactions arrive as session requests over the workbench HTTP/WS surface; approval decisions arrive through the workbench approval card path governed by `permission-flow`. No neutral event model is needed in this phase.

### Requirement: Neutral outbound presentation

**Reason**: The channel-agnostic outbound card model served card-based delivery to chat platforms; with Feishu/IM moved out there is no downstream channel to render it, and workbench presentation is specified by the `webui` capability.

**Migration**: Presentation lives in the workbench UI. Approval cards in the web UI remain governed by `permission-flow`; turn content rendering is governed by `webui` / transcript capabilities.

### Requirement: Adapter registry

**Reason**: Channel adapters existed to plug concrete chat channels (Feishu) next to the web surface; with the chat channel moved to a later phase, there is no adapter registry to specify.

**Migration**: The workbench addresses sessions by the `ChannelKey` retained in this capability; re-introducing channels in a later phase would re-introduce their adapters with them.
