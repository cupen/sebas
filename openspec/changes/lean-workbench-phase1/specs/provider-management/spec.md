## MODIFIED Requirements

### Requirement: Mode switching

Switching the provider mode on the provider management surface SHALL write
the mode to the provider store and refresh the surface in place. Only the
modes `Off` and `Direct` exist. Switching to `Direct` while no default
provider is selected SHALL auto-fill the alphabetically-first provider as
the default (without setting a default model). The persisted mode value
SHALL be `off` or `direct`; a store carrying the pre-rename value `gateway`
SHALL fail to parse — nothing was released under the old value, so no alias
is kept.

#### Scenario: direct auto-fill

- **WHEN** the operator switches to `Direct` with providers `alpha` and
  `zeta` configured and no default selection
- **THEN** the provider store records mode `direct` with default provider
  `alpha`, and the refreshed surface marks `alpha` as the DIRECT default

#### Scenario: router mode write

- **WHEN** a client attempts to select a `Router` mode
- **THEN** the mode does not exist in this phase: the request is rejected as
  invalid, the store keeps `off` or `direct`, and nothing is spawned through a
  gateway

#### Scenario: pre-rename state value rejected

- **WHEN** the provider store contains `"kind": "gateway"`
- **THEN** parsing fails with an error naming the store instead of silently
  guessing the mode

### Requirement: Direct mode env translation

In `Direct` mode the spawn SHALL resolve the selected provider from the
provider store; a name not found there falls back to Off-mode behavior (no
env) rather than aborting. The resolved provider is translated to env vars:
Anthropic-protocol providers get
`ANTHROPIC_BASE_URL` + `ANTHROPIC_AUTH_TOKEN`; OpenAI-protocol providers
get `OPENAI_BASE_URL` + `OPENAI_API_KEY`, sourced from the
chat-completions slot (a Responses-only provider is not spawnable for
Direct mode and yields a resolution error). Protocol resolution prefers an
explicit `protocol` field (a missing required URL then aborts); with
`auto`, the Anthropic slot is preferred and the chat-completions slot used
only when the Anthropic URL is absent. Auth resolution prefers a stored
plain-text API key (used with a warning) and otherwise requires the
`api_key_env` variable to resolve — an unresolvable key aborts.

#### Scenario: anthropic env translation

- **WHEN** Direct mode resolves provider `alpha` with an Anthropic base URL
  and API key
- **THEN** the child env contains `ANTHROPIC_BASE_URL` and
  `ANTHROPIC_AUTH_TOKEN` for that provider

#### Scenario: openai env uses chat slot

- **WHEN** Direct mode resolves an OpenAI-protocol provider that sets both
  OpenAI slots
- **THEN** `OPENAI_BASE_URL` carries the chat-completions slot URL

#### Scenario: unknown provider falls back

- **WHEN** Direct mode names provider `ghost` that does not exist in the
  provider store
- **THEN** the child spawns with no provider env (Off-like behavior) and no
  error is raised

#### Scenario: missing api key env aborts

- **WHEN** the provider's auth uses `api_key_env = "MISSING_VAR"` and that
  variable is unset in the spawn environment
- **THEN** the spawn resolves to an error carrying the reason

### Requirement: Secret masking

Provider API keys SHALL never be echoed: the provider management surface
shows only `已配置` / `未配置`; listings mask the key as `••••••`; edit forms
never pre-fill a secret field; submitting an empty secret field preserves
the stored key rather than clearing it.

#### Scenario: masked display

- **WHEN** the provider list entry for `alpha` (which has an API key)
  renders
- **THEN** it shows `API Key: 已配置` and no key material

#### Scenario: empty submit preserves key

- **WHEN** the user edits provider `alpha` and submits the form with the API
  key field left empty
- **THEN** the stored API key is unchanged

### Requirement: Model probing

The probe-models action SHALL be available for providers with at least one usable base
URL slot, for preset-derived providers (using the preset's code-table base URLs) as
well as custom ones. Probing is performed by the workbench process on behalf of the
requesting surface: it issues a single `GET` (5 s timeout) to one URL —
`{base_url_openai_chat}/models` when set, else
`{base_url_openai_responses}/models`, else
`{base_url_anthropic}/v1/models` — authenticating with the provider's resolved key
(plain-text key preferred, else the `api_key_env` value), and parses the `data[].id`
array. The upstream response carries model ids only: context window and similar
parameters SHALL be resolved from the local static table by id, and an unknown id
SHALL fall back to the documented default and be labelled unknown rather than guessed
from its name. Any error message SHALL be sanitized of key material.

For the workbench settings surface, the probe entry SHALL live inside the provider
editor and its result SHALL replace the editor's in-memory model list wholesale
(deduplicated by id; existing entries whose ids survive the fetch keep their manually
assigned capability tags); the replacement is persisted only when the operator saves
the editor, and cancelling the editor discards the fetched list. The fetch itself
writes no provider field and, for preset-derived providers, leaves the preset's
code-table data unchanged.

#### Scenario: single-URL probe choice

- **WHEN** a provider has both `base_url_openai_chat` and
  `base_url_anthropic` set and the operator clicks probe
- **THEN** only the OpenAI chat `/models` endpoint is queried; there is no
  fallback attempt against the Anthropic URL on failure

#### Scenario: catalog writeback and default selection

- **WHEN** the probe against a custom provider returns models `m1` and `m2`
  and the operator saves the editor
- **THEN** the provider's model list contains `m1` and `m2`; choosing `m2` as
  the default model is a separate edit committed with the same save — there is
  no IM result card to click

#### Scenario: webui editor draft replacement

- **WHEN** the operator opens the editor for a custom provider whose model
  list contains `m1` (tagged `vision`) and runs probe, and the upstream returns
  `m1`, `m2`
- **THEN** the editor draft lists `m1` (still tagged `vision`) and `m2` (implicit
  text only), and the stored provider is unchanged until the editor is saved

#### Scenario: preset-derived probe is report-only

- **WHEN** the probe succeeds against a preset-derived provider
- **THEN** the editor draft lists the models and can set the default model,
  but the fetch writes no provider field and the preset's code-table data is
  unchanged

#### Scenario: probe without openai URL

- **WHEN** a provider defines only `base_url_anthropic`
- **THEN** the probe targets `{base_url_anthropic}/v1/models`（Anthropic 槽位同样是
  usable base URL，单 URL 选择规则覆盖该形态）

#### Scenario: probe without usable base URL

- **WHEN** a provider defines no base URL in any slot
- **THEN** the editor renders no probe entry for it

#### Scenario: upstream parameters are not invented

- **WHEN** the probe returns a model id absent from the local static table
- **THEN** the result entry carries the id with its parameters marked unknown and
  the documented default applied, rather than a value derived from the model's name

#### Scenario: key material never reaches the result

- **WHEN** the probe succeeds or fails
- **THEN** neither the result presentation nor the error text contains the
  provider's key or the `api_key_env` value

### Requirement: Provider CRUD forms

The create/edit forms SHALL capture: preset form — name, preset selection,
API key (secret input), default model, protocol; custom form — the same
plus the three base URL slots (`base_url_anthropic`,
`base_url_openai_chat`, `base_url_openai_responses`) and `api_key_env`.
The preset form SHALL NOT offer base URL or models-catalog inputs:
preset-derived providers resolve those from the code table. A form submit
with an id matching an existing provider updates it; with an unknown id
inserts it; without an id a new provider is created. Deleting a provider
SHALL record a tombstone and clear the default selection if it pointed at
the deleted provider.

#### Scenario: preset form has no URL inputs

- **WHEN** the user opens the create-from-preset form for preset `glm`
- **THEN** the form offers name, preset, API key, default model, and
  protocol inputs only, with the preset's base URLs displayed as read-only
  code-owned values

#### Scenario: preset defaults normalizer

- **WHEN** the user creates a provider from preset `deepseek` submitting
  only a name and an API key
- **THEN** the stored provider carries no base URL or models fields — it
  resolves the preset's data from the code table — while a default model
  the user typed is preserved verbatim

#### Scenario: custom form captures three slots

- **WHEN** the user opens the custom-provider form
- **THEN** it offers all three base URL slots plus `api_key_env`, and
  validation rejects a submit that leaves all three slots empty

#### Scenario: delete clears default

- **WHEN** the user deletes provider `alpha` which is the current DIRECT
  default
- **THEN** the provider store records a tombstone for `alpha` and the
  default selection is cleared

### Requirement: Set default provider and model from the page

The provider management page SHALL let the operator mark a provider as the
default for new sessions and pick that provider's default model, and SHALL
show which provider and model are currently the default. Setting the default
SHALL persist across restarts (in the workbench process's state store
alongside the provider data) and SHALL NOT alter any existing session's
model. Clearing the default SHALL return new sessions to the execution
body's built-in default.

#### Scenario: set default from the page

- **WHEN** the operator marks provider `glm` with model `m2` as the default
- **THEN** the page shows `glm` / `m2` as the current default, and the
  value survives a workbench restart

#### Scenario: existing sessions are untouched

- **WHEN** the default changes while a session runs with its own selected
  model
- **THEN** that session keeps its selected model for subsequent turns

#### Scenario: clear the default

- **WHEN** the operator clears the default
- **THEN** new sessions use their execution body's built-in default and the
  page shows no default

### Requirement: Core owns provider and model data

The provider and model store SHALL be owned by the workbench process: its
state store SHALL be the only writer, and the provider management surface,
the spawn-time provider resolution, and any operator-facing management path
SHALL obtain and mutate provider, model, and default data through it. There
is no read-only secondary consumer and no subscription channel: an edit
committed through the workbench SHALL take effect for sessions spawned
afterwards without any restart. Default provider and default model SHALL be
stored with the provider data, not in a separate process-owned file.

#### Scenario: management edit is observed by every reader

- **WHEN** the provider management surface stores a provider
- **THEN** the write is committed by the workbench process's state store,
  and a later read from the management surface and a later spawn-time
  resolution observe the same value

#### Scenario: card edit is written by core

- **WHEN** the operator stores a provider through the settings surface
- **THEN** the write is committed by the workbench process's state store, and a
  later read from the settings surface and a later spawn-time resolution
  observe the same value (the Feishu card surface no longer exists)

#### Scenario: router cannot write provider data

- **WHEN** any management write is attempted while the workbench process is not
  running
- **THEN** nothing is written: the store is owned by that process, and no
  separate router exists that could hold or write provider data

#### Scenario: defaults live with provider data

- **WHEN** the operator sets the default provider and model
- **THEN** the workbench stores them alongside provider data, and they
  survive a workbench restart without a separate defaults file

#### Scenario: edits reach later spawns without a restart

- **WHEN** a provider change is committed while sessions are running
- **THEN** sessions spawned afterwards resolve by the new configuration,
  with no workbench restart and no push channel involved

#### Scenario: router reads a core change without a restart

- **WHEN** a provider change is committed while sessions are running
- **THEN** sessions spawned afterwards resolve by the new configuration without
  a restart; no router process or subscription channel exists to observe it

### Requirement: Model entries carry capability tags

A provider's model list SHALL be a list of entries rather than a list of bare strings.
Each entry SHALL carry the model id and that model's capability tags. `text` SHALL be
implicit for every entry and SHALL NOT be stored; `vision`, `audio`, and `video` SHALL be
explicit and selectable, marking a model that accepts image, audio, or video input
respectively. Tags SHALL be per entry and editable by the operator. Legacy stored lists of
bare strings SHALL be accepted on read and normalised to entries carrying `text` alone, so
existing data keeps working without an offline migration. Capability tags SHALL be
metadata: they SHALL NOT alter model resolution, protocol selection, or whether a request is
accepted.

#### Scenario: an entry carries its id and tags

- **WHEN** a provider's model list is read
- **THEN** each element is an entry exposing its model id and its capability tags, with
  `text` implied on every entry

#### Scenario: multimodal tags are stored explicitly

- **WHEN** the operator marks a model as accepting image input
- **THEN** that entry carries `vision` in addition to the implicit `text`, and the other
  tags stay absent

#### Scenario: legacy string lists are accepted

- **WHEN** a provider's stored model list is still a list of bare strings
- **THEN** it is read as entries whose ids are those strings, each carrying `text` alone,
  with no error and no offline migration step

#### Scenario: tags do not gate requests

- **WHEN** a request targets a model whose tags omit `vision`
- **THEN** the request is resolved and served exactly as it would be without any
  capability tag

## REMOVED Requirements

### Requirement: /provider main card layout

**Reason**: the Feishu `/provider` card surface is removed in this phase;
provider management is served by the workbench web UI only.
**Migration**: use the provider management page in the workbench for mode
switching, provider CRUD, defaults, and probing.

### Requirement: Router mode env translation

**Reason**: the Router provider mode is removed — provider mode is only Off
or Direct, and the model gateway moved to a later phase.
**Migration**: point agent children directly at a provider (Direct mode) or
run without provider env (Off mode).

### Requirement: Provider card reflects store availability

**Reason**: it governed the Feishu `/provider` card flow, which is removed
in this phase.
**Migration**: honest unavailable states for retained surfaces are governed
by the state-store unavailable-store contract and the workbench `webui`
specification.
