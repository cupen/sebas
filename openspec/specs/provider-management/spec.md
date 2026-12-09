# provider-management Specification

## Purpose
Covers the provider lifecycle as surfaced to the user: the provider
management surface (CRUD forms, presets and defaults, model probing, secret
masking) and the in-process resolution the built-in `sebas` agent uses to
reach the selected provider. Provider mode is persisted state with no
spawn-time consumer: no ACP child receives provider-derived environment
variables or arguments.

## Requirements

### Requirement: Provider CRUD forms

The provider editor SHALL be a single form whose field set follows the preset
selection. With a preset selected it SHALL capture the instance name
(defaulting to the preset name), the API key as a secret input, and the
default model, and SHALL NOT offer a base URL input, a models catalog, or a
protocol input: preset-derived providers resolve base URLs and the model
catalog from the code table. Without a preset it SHALL capture the instance
name, the API key as a secret input, one base URL, the model entries, the
default model, and `api_key_env`; that base URL SHALL be stored as
`base_url_anthropic`. `base_url_openai_chat` and `base_url_openai_responses`
SHALL NOT be user inputs, and a save SHALL leave their stored values
unchanged. A provider SHALL carry one protocol surface as far as the editor is
concerned: a second surface requires a second provider row. The editor SHALL
NOT offer a protocol input. A form submit with an
id matching an existing provider updates it; with an unknown id inserts it;
without an id a new provider is created. Deleting a provider SHALL record a
tombstone and clear the default selection if it pointed at the deleted
provider.

#### Scenario: preset form has no URL inputs

- **WHEN** the user opens the create-from-preset form for preset `glm`
- **THEN** the form offers name, preset, API key, and default model inputs
  only; neither a base URL input nor the models catalog is rendered

#### Scenario: preset defaults normalizer

- **WHEN** the user creates a provider from preset `deepseek` submitting
  only a name and an API key
- **THEN** the stored provider carries no base URL or models fields — it
  resolves the preset's data from the code table — while a default model
  the user typed is preserved verbatim

#### Scenario: custom form captures three slots

- **WHEN** the user opens the custom-provider form
- **THEN** it offers a single base URL input plus `api_key_env`, that URL is
  stored as `base_url_anthropic`, and a submit that leaves the URL empty is
  accepted with a warning rather than rejected

#### Scenario: openai slots are not user inputs

- **WHEN** the user saves a custom provider that stores `base_url_openai_chat`
  or `base_url_openai_responses`
- **THEN** those slots keep their stored values and the editor offers no input
  for them

#### Scenario: an editor-created provider carries one protocol surface

- **WHEN** a provider is created through the editor
- **THEN** the stored entry carries exactly one base URL slot —
  `base_url_anthropic` — and no protocol pin; a second protocol surface
  requires a second provider row

#### Scenario: delete clears default

- **WHEN** the user deletes provider `alpha` which is the current DIRECT
  default
- **THEN** the provider store records a tombstone for `alpha` and the
  default selection is cleared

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

A provider row that declares itself an in-process fake provider (`protocol = "fake"`) has no
upstream to query: its probe SHALL answer with the scenario-model catalogue (`test`,
`test/text`, `test/long`, `test/thinking`, `test/tool-use`, `test/tools-parallel`,
`test/full`, `test/empty`, `test/error`) and SHALL NOT issue any request or require a key.

For the workbench settings surface, the probe entry SHALL live inside the provider
editor and its result SHALL replace the editor's in-memory model list wholesale
(deduplicated by id; existing entries whose ids survive the fetch keep their manually
assigned capability tags); the replacement is persisted only when the operator saves
the editor, and cancelling the editor discards the fetched list. The probe SHALL
also be available while creating a provider that is not yet stored, dialing the
editor's unsaved base URL and its unsaved plain-text API key; the draft probe
SHALL NOT resolve any environment variable named by the client. The editor's single base URL is the
Anthropic endpoint, so the fetch dials `{base_url}/v1/models`; a vendor that serves no
such endpoint SHALL be reported as a fetch failure that leaves the draft untouched. A
preset-derived provider's editor exposes no model list, so its probe SHALL act as a
connectivity check that reports the upstream model count and modifies no list. The
fetch itself writes no provider field and, for preset-derived providers, leaves the
preset's code-table data unchanged.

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
- **THEN** the editor reports the upstream model count as a connectivity
  result, no model list changes, the fetch writes no provider field, and the
  preset's code-table data is unchanged

#### Scenario: probe before the provider is stored

- **WHEN** the operator runs probe from the create editor for a provider that
  is not yet stored
- **THEN** the workbench dials the editor's unsaved endpoint with the unsaved
  API key and returns the model ids, and no provider field is written

#### Scenario: draft probe without a credential

- **WHEN** the operator runs probe from the create editor with no key entered
- **THEN** the request carries no authorization header and the upstream's
  answer is reported as it is

#### Scenario: probe without openai URL

- **WHEN** a provider defines only `base_url_anthropic`
- **THEN** the probe targets `{base_url_anthropic}/v1/models`（Anthropic 槽位同样是
  usable base URL，单 URL 选择规则覆盖该形态）

#### Scenario: probe without usable base URL

- **WHEN** a provider that is not an in-process fake provider defines no base URL in any slot
- **THEN** the editor renders no probe entry for it

#### Scenario: upstream parameters are not invented

- **WHEN** the probe returns a model id absent from the local static table
- **THEN** the result entry carries the id with its parameters marked unknown and
  the documented default applied, rather than a value derived from the model's name

#### Scenario: key material never reaches the result

- **WHEN** the probe succeeds or fails
- **THEN** neither the result presentation nor the error text contains the
  provider's key or the `api_key_env` value

#### Scenario: fake provider probe answers from the scenario catalogue

- **WHEN** the operator probes a provider row with `protocol = "fake"`
- **THEN** the result lists the scenario models and no upstream request is made
- **AND** the row needs neither a base URL nor a key to be probed

### Requirement: Preset data follows the code table

The built-in preset table SHALL remain hardcoded in the application code and SHALL be
read-only data that is never rewritten by any surface. A provider that selects a preset
(by name or explicit `preset` field) SHALL resolve its base URLs from that table at
load/resolve time — never from a persisted copy — so an application update that changes a
preset's URLs automatically applies to every provider derived from it without any
stored-data change. An explicit base URL on a preset-derived provider SHALL be a
configuration error, not a silent overwrite of preset data.

The provider's **model list is core-owned data, not preset data**. It is seeded from the
preset's code-table list when the provider is created, and after that the operator may add,
remove, or reorder models through the ordinary provider-management surface for a custom
provider. A preset-derived provider's editor SHALL NOT offer model-list editing, and a save
from that editor SHALL leave the provider's stored model list unchanged; the store SHALL
still accept a model list for such a provider from an API client. The code table
is therefore a starting point rather than the authority: the same preset can back providers
with different model lists, and a preset's own list is never modified by a provider edit.

#### Scenario: derived provider resolves from code

- **WHEN** a provider entry names preset `deepseek` with no URL or models fields of its own
- **THEN** it resolves with the `deepseek` preset's base URLs and models from the built-in
  table

#### Scenario: code preset update propagates

- **WHEN** the application updates preset `kimi`'s URLs and the user restarts (or
  hot-reloads) without touching stored provider data
- **THEN** the preset-derived provider `kimi` serves the new URLs

#### Scenario: URL override rejected

- **WHEN** a preset-derived provider entry sets any explicit base URL slot
- **THEN** configuration parsing fails with an error explaining that preset-derived
  providers follow the code table

#### Scenario: api key stays user-owned

- **WHEN** the user stores an API key on a preset-derived provider and the application later
  ships a changed preset
- **THEN** the stored key is untouched by the preset update

#### Scenario: model list is editable per provider

- **WHEN** the operator adds a model to a custom provider
- **THEN** that provider's stored model list contains it while a second provider keeps its
  own list

#### Scenario: preset-derived editor leaves the model list unchanged

- **WHEN** the operator saves a preset-derived provider after changing only its default
  model
- **THEN** the provider's stored model list is unchanged and the preset's code-table list
  is unchanged

#### Scenario: editing a provider never rewrites the preset table

- **WHEN** the operator edits the model list of a custom provider
- **THEN** the code table's entries are unchanged, and a provider created later from the
  same preset starts from the code-table list again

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

### Requirement: Provider mode does not shape the ACP child spawn

Spawning or resuming an ACP-backed session SHALL hand the child the agent's configured launch argv unchanged, and SHALL NOT inject any provider-derived environment variable into it: no provider endpoint or credential variable, no model cover variable, and no `--model` argument (the child inherits the OS environment as-is; the workbench adds nothing on top). The persisted provider mode (`off` / `direct`) and the default selection SHALL remain state-store data with no spawn-time consumer, so switching the mode or the default selection SHALL NOT change what a new or resumed ACP child receives. Provider and model selection SHALL take effect only through the built-in `sebas` agent, which resolves the selected provider in-process from the provider registry and SHALL keep the credential in memory — never in a child process's argv or environment.

#### Scenario: ACP spawn carries no provider env

- **WHEN** a session is created for an ACP agent while the provider store holds
  mode `direct` and a default selection
- **THEN** the child is launched with the configured command argv and an empty
  `extra_env` — no provider endpoint, credential, or model cover variable

#### Scenario: no model flag is appended

- **WHEN** the default selection names a provider and a model
- **THEN** no `--model` argument is added to the ACP child's argv, and no model
  cover variable is set

#### Scenario: resume applies the same empty injection

- **WHEN** an ACP session is resumed
- **THEN** the resumed child receives the same unchanged argv and the same empty
  env injection as a fresh spawn

#### Scenario: default selection stays in-process for the built-in agent

- **WHEN** a session runs on the built-in `sebas` agent with a default selection
  naming provider `alpha`
- **THEN** the kernel resolves `alpha`'s endpoint and credential from the
  provider registry in-process, and no child process receives them in argv or
  env

### Requirement: Provider and alias mutations are role-gated

Mutations on the provider surface — creating, editing, or deleting providers (including API key material) — SHALL require the `settings.manage` permission (root and admin). Members and viewers SHALL be read-only: the server SHALL reject their mutations with 403 and persist nothing, and the WebUI SHALL hide or disable those controls. Reading the provider list, presets, and default selection stays open to every signed-in role; `POST /api/providers/{name}/probe` and the draft probe route are read-only probes, ungated.

#### Scenario: Member cannot mutate a provider

- **WHEN** a signed-in member creates (`POST /api/providers`), edits (`PUT /api/providers/{name}`), or deletes (`DELETE /api/providers/{name}`) a provider, via the API directly or the settings UI
- **THEN** the server rejects the mutation with 403 and no store change occurs
- **AND** the settings UI does not offer the mutation controls to that member

#### Scenario: Admin retains full provider management

- **WHEN** a signed-in admin creates, edits, or deletes a provider
- **THEN** the mutation succeeds and is reflected in the provider list

#### Scenario: Viewer sees the provider list read-only

- **WHEN** a signed-in viewer opens the provider settings
- **THEN** the list is visible read-only, with no mutation controls offered

#### Scenario: Probe stays ungated

- **WHEN** a signed-in member calls `POST /api/providers/{name}/probe`
- **THEN** the probe is served; the read-only probe is not role-gated

#### Scenario: Draft probe stays ungated

- **WHEN** a signed-in member calls the draft probe route
- **THEN** the probe is served and nothing is persisted; the read-only probe is not
  role-gated

### Requirement: Provider role gating depends on the auth mode

The role gate above SHALL apply only when `[service.webui] auth` is `rbac` or `token`; under `token` every authenticated request is root. When `auth` is absent or empty, provider mutations SHALL NOT be role-gated: they are accepted without a session, subject only to the request-source guard stated in the `webui` specification.

#### Scenario: No auth configured leaves mutations ungated

- **WHEN** `auth` is absent and a client creates or edits a provider without a session
- **THEN** the mutation succeeds, subject only to the request-source guard

### Requirement: Editing preserves fields the editor does not expose

An edit to a stored provider SHALL preserve every field the request omits: the update
path SHALL merge the submitted fields into the stored entry instead of replacing it. An
omitted field SHALL keep its stored value; a field submitted as `null` or an empty
string SHALL be cleared. `api_key` is the exception: an omitted or empty value SHALL
preserve the stored key, and only `null` SHALL clear it. Creating a provider SHALL write
exactly the submitted fields.

#### Scenario: omitted field keeps its stored value

- **WHEN** an update submits only `default_model` for a provider that stores `protocol`,
  `model_map`, and a model list
- **THEN** those fields keep their stored values and only `default_model` changes

#### Scenario: explicit empty clears a field

- **WHEN** an update submits `base_url_openai_chat` as an empty string
- **THEN** that slot is cleared and every other field is unchanged

#### Scenario: empty key preserves the stored key

- **WHEN** an update submits `api_key` as an empty string or omits it
- **THEN** the stored key is unchanged

#### Scenario: null key clears the stored key

- **WHEN** an update submits `api_key` as `null`
- **THEN** the stored key is removed

#### Scenario: create writes exactly the submitted fields

- **WHEN** a provider is created with a name and an API key
- **THEN** the stored entry contains exactly those fields

### Requirement: Kernel availability is reported honestly

The provider editor and the provider list SHALL each report whether the built-in `sebas`
kernel can resolve a provider: an Anthropic endpoint (its own or its preset's), a
credential (a stored key or a resolvable `api_key_env`), and a protocol that is not pinned
to openai. For a preset-derived draft the credential also counts when the workbench
reports that preset's own environment variable as set. An in-process fake provider SHALL
count as available. The report SHALL name the missing piece and SHALL NOT block saving.
The editor's report reflects the stored row plus the inputs typed into the editor, so a
pending clear of `api_key_env` takes effect on save.

#### Scenario: missing endpoint is named

- **WHEN** a custom provider has no Anthropic base URL
- **THEN** the surface reports that the kernel cannot resolve it because no Anthropic
  endpoint is configured

#### Scenario: missing credential is named

- **WHEN** a provider has an Anthropic endpoint but neither a stored key nor a resolvable
  `api_key_env`
- **THEN** the surface reports that the kernel cannot resolve it because no credential is
  available

#### Scenario: openai protocol is reported as unusable

- **WHEN** a provider's stored protocol is `openai`
- **THEN** the surface reports that the kernel cannot resolve it

#### Scenario: fake provider counts as available

- **WHEN** a provider row declares `protocol = "fake"`
- **THEN** the surface reports the kernel as available without requiring an endpoint or a
  credential

#### Scenario: report does not block saving

- **WHEN** the operator saves a provider the report marks as unusable
- **THEN** the save succeeds and the stored provider is unchanged by the report

#### Scenario: preset-derived draft uses the preset's environment credential

- **WHEN** the operator creates a provider from a preset whose environment
  variable the workbench reports as set, without typing an API key
- **THEN** the surface does not report a missing credential

### Requirement: Editor validation blocks only on a missing or duplicate name

The provider editor SHALL reject a submit only when the instance name is missing or
already used by another stored provider. Every other condition — no base URL, a base
URL that is not an http or https URL, no credential, a default model absent from the
model entries, a duplicate model id — SHALL be reported as a warning that does not
prevent saving.

#### Scenario: missing name is rejected

- **WHEN** the operator submits the editor with an empty instance name
- **THEN** the submit is rejected and no provider is written

#### Scenario: duplicate name is rejected

- **WHEN** the operator submits an instance name already used by another stored provider
- **THEN** the submit is rejected and the page shows the duplicate-name error

#### Scenario: empty base URL saves with a warning

- **WHEN** the operator submits a custom provider with the base URL left empty
- **THEN** the provider is saved and the editor reports the missing endpoint as a warning

#### Scenario: malformed url saves with a warning

- **WHEN** the operator submits a base URL that is not an http or https URL
- **THEN** the provider is saved and the editor reports the malformed URL as a warning

#### Scenario: default model outside the list warns

- **WHEN** the operator submits a default model that is not among the model entries
- **THEN** the provider is saved and the editor reports the mismatch as a warning
