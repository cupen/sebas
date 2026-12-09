# provider-management Specification

## Purpose
Covers the provider lifecycle as surfaced to the user: the provider
management surface (CRUD forms, defaults, model probing, secret masking) and
the in-process resolution the built-in `sebas` agent uses to reach the
selected provider. A provider entry is a three-field contract — one
`base_url`, an optional `api_key`, and a plain list of model ids — with no
preset table, no wire protocol choice, no alternative URL slots, no model
rename map, no environment-variable key reference, and no per-model capability
metadata. There is no persisted provider mode: no ACP child receives
provider-derived environment variables or arguments.

## Requirements

### Requirement: Provider CRUD forms

The create/edit form SHALL capture exactly: the provider name, the base URL
(`base_url`), the API key (secret input, optional), and the model id list
(`models`, free text). No other input SHALL exist: no preset selection, no
wire protocol, no additional base URL slots, no model rename map, no
`api_key_env` fallback, no per-model capability tags, and no separate default
model field — the first model id in the list is that provider's default
model. A submit carrying a name matching an existing provider updates it;
with an unknown name it inserts it. Deleting a provider SHALL record a
tombstone and clear the default selection if it pointed at the deleted
provider.

The server SHALL reject an item carrying any field outside
`{base_url, api_key, models}` by naming the offending field and the legal set.
`base_url` SHALL be an `http(s)://` endpoint root or `fake://` (the in-process
fake upstream); a missing `base_url` SHALL be a typed rejection. An empty or
absent `api_key` means anonymous access. `models` SHALL be trimmed and
deduplicated; a row with a real endpoint SHALL carry at least one model id,
because the kernel sends requests by model id and an empty list cannot serve.
A `fake://` row SHALL reject `api_key` and MAY omit `models`.

#### Scenario: form captures the three fields

- **WHEN** the user opens the provider create form
- **THEN** it offers name, base URL, API key, and the model id list — and no
  preset, protocol, rename-map, env-key, capability, or default-model input

#### Scenario: unknown field is refused by name

- **WHEN** a create request carries `preset` (or any other field outside the
  legal set)
- **THEN** the request is rejected with a typed error naming that field and
  the legal fields, and no row is written

#### Scenario: missing base URL is refused

- **WHEN** a create request omits `base_url`
- **THEN** the request is rejected with a typed error naming `base_url`, and
  no row is written

#### Scenario: a real endpoint row needs a model id

- **WHEN** a create request carries an `http(s)://` base URL and an empty
  `models` list
- **THEN** the request is rejected with a typed error stating that at least
  one model id is required, and no row is written

#### Scenario: first model id is the provider default

- **WHEN** the operator stores `models = ["m1", "m2"]` on provider `alpha`
  without touching the default selection
- **THEN** a session that resolves `alpha` without an explicit model runs on
  `m1`

#### Scenario: delete clears default

- **WHEN** the user deletes provider `alpha` which is the current default
- **THEN** the provider store records a tombstone for `alpha` and the default
  selection is cleared

### Requirement: Secret masking

Provider API keys SHALL never be echoed: the provider management surface
shows only `已配置` / `未配置`; listings mask the key as `••••••`; edit forms
never pre-fill a secret field; submitting an empty secret field preserves
the stored key rather than clearing it. The plaintext key in the state store
is the only key source — the contract carries no environment-variable
reference.

#### Scenario: masked display

- **WHEN** the provider list entry for `alpha` (which has an API key)
  renders
- **THEN** it shows `API Key: 已配置` and no key material

#### Scenario: empty submit preserves key

- **WHEN** the user edits provider `alpha` and submits the form with the API
  key field left empty
- **THEN** the stored API key is unchanged

#### Scenario: anonymous row is not a missing key

- **WHEN** a provider is stored without an API key
- **THEN** the row shows `未配置` and resolves as anonymous access, without
  an error

### Requirement: Stored rows report usability honestly

The provider list SHALL report, per stored row, whether the built-in `sebas`
kernel can resolve it under the three-field contract: `usable`, plus a `reason`
when it cannot. A row that fails contract validation — a legacy field shape, a
missing `base_url`, a real endpoint without a model id, a `fake://` row
carrying key material — SHALL be listed as unusable with the validation reason
named, never as usable and never as a failed request. The row SHALL still
return its own model ids so the edit form can pre-fill them. Reporting SHALL
NOT block saving: the mutation path validates on its own and rejects an invalid
submission with a typed error.

#### Scenario: legacy row is marked unusable

- **WHEN** the store holds a provider row that carries retired fields instead
  of `base_url`
- **THEN** the list returns that row with `usable: false` and a `reason` naming
  the offending field, and the request succeeds

#### Scenario: unusable row cannot become the default

- **WHEN** the operator views a row marked unusable
- **THEN** the surface offers no way to make it the default provider

#### Scenario: saving is not blocked by the report

- **WHEN** the operator submits a valid provider while another row is unusable
- **THEN** the submission is stored and the unusable row is unchanged

### Requirement: Model probing

The probe-models action SHALL be available for any provider whose `base_url`
is set. Probing is performed by the workbench process on behalf of the
requesting surface: it issues a single `GET` (5 s timeout) to
`{base_url}/v1/models`, authenticating with the provider's stored key when
there is one, and parses the `data[].id` array. The upstream response carries
model ids only, and model ids SHALL be treated as opaque strings: no context
window or other parameter SHALL be resolved from a local static table or
guessed from a model's name. Any error message SHALL be sanitized of key
material.

A provider row whose `base_url` is `fake://` has no upstream to query: its
probe SHALL answer with the scenario-model catalogue (`test`, `test/text`,
`test/long`, `test/thinking`, `test/tool-use`, `test/tools-parallel`,
`test/full`, `test/empty`, `test/error`) and SHALL NOT issue any request or
require a key.

For the workbench settings surface, the probe entry SHALL live inside the
provider editor and its result SHALL replace the editor's in-memory model id
list wholesale (deduplicated, order preserved); the replacement is persisted
only when the operator saves the editor, and cancelling the editor discards
the fetched list. The fetch itself writes no provider field.

The editor's create mode SHALL offer the same entry against an **unsaved**
draft: `POST /api/providers/probe-draft` takes `{base_url, api_key?}`, is
validated by the same field rules as a stored row except that no model list is
required (the probe is what produces it), and dials `{base_url}/v1/models`
exactly as the stored-row probe does — the typed key when there is one, no
credential header when the key field is empty. It SHALL persist nothing and
SHALL NOT create a provider row; a `fake://` draft answers from the
scenario-model catalogue without a request. Unknown fields (including retired
ones such as `protocol` and `api_key_env`) SHALL be rejected by name with 400,
and an upstream failure SHALL be answered 502 with a sanitized cause while the
editor keeps the ids the operator typed — a failure is never presented as an
empty model list. Because the caller supplies both the endpoint and the key,
the draft probe SHALL require the `settings.manage` permission, unlike the
stored-row probe.

#### Scenario: single URL probe

- **WHEN** a provider has `base_url` set and the operator clicks probe
- **THEN** only `{base_url}/v1/models` is queried; there is no fallback
  attempt against any other URL on failure

#### Scenario: draft probe before the row exists

- **WHEN** the operator fills `base_url` in the create editor and clicks probe
- **THEN** `{base_url}/v1/models` is queried with the key typed into the
  editor, and the editor draft lists the returned ids
- **AND** no provider row exists afterwards; cancelling the editor discards
  the fetched ids

#### Scenario: draft probe failure keeps the draft

- **WHEN** a draft probe is rejected (unknown field → 400) or the upstream
  fails (→ 502)
- **THEN** the editor keeps the model ids the operator typed and shows the
  sanitized cause; the failure is not presented as an empty model list

#### Scenario: draft probe is not a free dial

- **WHEN** a signed-in member calls `POST /api/providers/probe-draft`
- **THEN** the request is rejected 403 and no upstream request is made

#### Scenario: catalog writeback

- **WHEN** the probe against a provider returns models `m1` and `m2` and the
  operator saves the editor
- **THEN** the provider's model list contains `m1` and `m2`; there is no IM
  result card to click

#### Scenario: webui editor draft replacement

- **WHEN** the operator opens the editor for a provider whose model list
  contains `m1` and runs probe, and the upstream returns `m1`, `m2`
- **THEN** the editor draft lists `m1` and `m2`, and the stored provider is
  unchanged until the editor is saved

#### Scenario: probe without base URL

- **WHEN** a provider that is not an in-process fake provider has no
  `base_url`
- **THEN** the editor renders no probe entry for it

#### Scenario: model ids are opaque

- **WHEN** the probe returns a model id that no local table knows
- **THEN** the result carries that id verbatim, with no invented parameters
  and no value derived from the model's name

#### Scenario: key material never reaches the result

- **WHEN** the probe succeeds or fails
- **THEN** neither the result presentation nor the error text contains the
  provider's key

#### Scenario: fake provider probe answers from the scenario catalogue

- **WHEN** the operator probes a provider row with `base_url = "fake://"`
- **THEN** the result lists the scenario models and no upstream request is
  made
- **AND** the row needs neither an endpoint nor a key to be probed

### Requirement: Set default provider and model from the page

The provider management page SHALL let the operator mark a provider as the
default for new sessions and pick that provider's default model, and SHALL
show which provider and model are currently the default. Setting the default
SHALL persist across restarts (in the workbench process's state store
alongside the provider data) and SHALL NOT alter any existing session's
model. Clearing the default SHALL return new sessions to the execution
body's built-in default.

The selection SHALL be readable through `GET /api/provider-defaults` and
writable through `PUT /api/provider-defaults` (body `{provider, model?}`)
and `DELETE /api/provider-defaults`. An unknown provider SHALL be answered
404; a model outside that provider's stored model list SHALL be a typed 400;
an omitted `model` stores no pinned model, so resolution falls back to the
provider row's first model id. A provider that cannot serve turns SHALL NOT
be selectable as the default.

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

#### Scenario: unknown provider is refused

- **WHEN** a client sets the default to a provider name that is not in the
  registry
- **THEN** the write is answered 404 and the stored default is unchanged

#### Scenario: model outside the row is refused

- **WHEN** a client sets the default to a model id that provider `glm` does
  not list
- **THEN** the write is answered with a typed 400 and the stored default is
  unchanged

#### Scenario: omitted model pins nothing

- **WHEN** a client sets the default provider without a model
- **THEN** the stored selection carries no pinned model, and resolution falls
  back to that provider row's first model id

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

#### Scenario: settings edit is written by core

- **WHEN** the operator stores a provider through the settings surface
- **THEN** the write is committed by the workbench process's state store, and a
  later read from the settings surface and a later spawn-time resolution
  observe the same value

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

#### Scenario: a new registration reaches the kernel without a restart

- **WHEN** a provider is created through the management surface while the
  workbench runs
- **THEN** the next session on the built-in `sebas` agent resolves that
  provider and the `sebas` execution body reports itself available, with no
  workbench restart

#### Scenario: a deletion is observed without a restart

- **WHEN** the provider the kernel was resolving is deleted through the
  management surface
- **THEN** later spawns no longer resolve it, and a default selection that
  pointed at it is cleared

### Requirement: Provider selection does not shape the ACP child spawn

Spawning or resuming an ACP-backed session SHALL hand the child the agent's configured launch argv unchanged, and SHALL NOT inject any provider-derived environment variable into it: no provider endpoint or credential variable, no model cover variable, and no `--model` argument (the child inherits the OS environment as-is; the workbench adds nothing on top). The default selection SHALL remain state-store data with no spawn-time consumer for ACP children, so changing the default selection SHALL NOT change what a new or resumed ACP child receives. Provider and model selection SHALL take effect only through the built-in `sebas` agent, which resolves the selected provider in-process from the provider registry and SHALL keep the credential in memory — never in a child process's argv or environment.

#### Scenario: ACP spawn carries no provider env

- **WHEN** a session is created for an ACP agent while the provider store
  holds a default selection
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

Mutations on the provider surface — creating, editing, or deleting providers (including API key material), and writing the default selection — SHALL require the `settings.manage` permission (root and admin). Members and viewers SHALL be read-only: the server SHALL reject their mutations with 403 and persist nothing, and the WebUI SHALL hide or disable those controls. Reading the provider list and the default selection stays open to every signed-in role; `POST /api/providers/{name}/probe` is a read-only probe, ungated. `POST /api/providers/probe-draft` writes nothing but dials an endpoint and key chosen by the caller, so it carries the same `settings.manage` gate as the mutations.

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

### Requirement: Provider role gating depends on the auth mode

The role gate above SHALL apply only when `[service.webui] auth` is `rbac` or `token`; under `token` every authenticated request is root. When `auth` is absent or empty, provider mutations SHALL NOT be role-gated: they are accepted without a session, subject only to the request-source guard stated in the `webui` specification.

#### Scenario: No auth configured leaves mutations ungated

- **WHEN** `auth` is absent and a client creates or edits a provider without a session
- **THEN** the mutation succeeds, subject only to the request-source guard
