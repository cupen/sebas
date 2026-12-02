# channels Specification

## Purpose

Defines the channel-agnostic session key (`ChannelKey`) that addresses sessions across the workbench. The former inbound event model, outbound presentation model, and adapter registry moved to a later phase; only the session key remains, and the workbench surface addresses sessions through it without reshaping core domain types. Terminology (session, project, workbench, channel, execution body) is defined in `openspec/glossary.md`.

## Requirements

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
