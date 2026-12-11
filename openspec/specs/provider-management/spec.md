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
(`base_url`), the API key (secret input, optional), the model id list
(`models`, an ordered list of model ids), and the optional per-model facts map
(`model_facts`, specified by `Per-model facts`). No other input SHALL exist:
no preset selection, no wire protocol, no additional base URL slots, no model
rename map, no `api_key_env` fallback, and no separate default model field —
the first model id in the list is that provider's default model. The editor
MAY present `models` as one row per id and MAY accept a pasted list (newline-
or comma-separated) that it splits into ids; what it submits is always the
ordered id array, never a blob the server has to parse. A submit carrying a
name matching an existing provider updates it; with an unknown name it inserts
it. Deleting a provider SHALL record a tombstone and clear the default
selection if it pointed at the deleted provider.

The name identifies the row rather than the item: it travels as the resource
key (the request body's `name` on create, the path on update, where a body
`name` is ignored), and the server SHALL strip it before validating the item
and SHALL reject an item carrying any field outside
`{base_url, api_key, models, model_facts}` by naming the offending field and
the legal set. `base_url` SHALL be an `http(s)://` endpoint root or `fake://`
(the in-process fake upstream); a missing `base_url` SHALL be a typed
rejection. An empty or absent `api_key` means anonymous access. `models` SHALL
be trimmed and deduplicated; a row with a real endpoint SHALL carry at least
one model id, because the kernel sends requests by model id and an empty list
cannot serve. A `fake://` row SHALL reject `api_key` and MAY omit `models`.

#### Scenario: form captures the three fields

- **WHEN** the user opens the provider create form
- **THEN** it offers name, base URL, API key, and the model id list — and no
  preset, protocol, rename-map, env-key, or default-model input
- **AND** each model row additionally offers the per-model facts controls
  specified by `Per-model facts`

#### Scenario: a pasted list becomes ordered ids

- **WHEN** the operator pastes `m1, m2` (or one id per line) into the model
  list and saves
- **THEN** the submitted `models` array is `["m1", "m2"]` in that order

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
guessed from a model's name — the operator-declared `model_facts` (see
`Per-model facts`) is the only source of per-model capability and token-size
values. Any error message SHALL be sanitized of key material.

A provider row whose `base_url` is `fake://` has no upstream to query: its
probe SHALL answer with the scenario-model catalogue (`test`, `test/text`,
`test/long`, `test/thinking`, `test/tool-use`, `test/tools-parallel`,
`test/full`, `test/empty`, `test/error`) and SHALL NOT issue any request or
require a key.

For the workbench settings surface, the probe entry SHALL live inside the
provider editor and its result SHALL replace the editor's in-memory model id
list wholesale (deduplicated, order preserved); the replacement is persisted
only when the operator saves the editor, and cancelling the editor discards
the fetched list. The fetch itself writes no provider field. The editor SHALL
dial the endpoint currently in the editor: in edit mode, when the base URL
differs from the stored row's or the operator typed a key, it SHALL use the
draft probe route with the typed key; only when the base URL is unchanged and
no key was typed may it use the stored-row probe, which carries the stored
key. The editor MAY run the probe without an explicit click while its model
id list is still empty (for example when the base URL field loses focus);
such an automatic probe SHALL NOT replace a list the operator has already
edited, and its failure SHALL be reported as a hint rather than as an error
state.

The editor SHALL offer the same entry against an **unsaved** draft — always
in create mode, and in edit mode whenever the endpoint or key in the editor
differs from the stored row: `POST /api/providers/probe-draft` takes
`{base_url, api_key?}`, is validated by the same field rules as a stored row
except that no model list is required (the probe is what produces it), and
dials `{base_url}/v1/models` exactly as the stored-row probe does — the typed
key when there is one, no credential header when the key field is empty. It
SHALL persist nothing and SHALL NOT create a provider row; a `fake://` draft
answers from the scenario-model catalogue without a request. Unknown fields
(including retired ones such as `protocol` and `api_key_env`) SHALL be
rejected by name with 400, and an upstream failure SHALL be answered 502 with
a sanitized cause while the editor keeps the ids the operator typed — a
failure is never presented as an empty model list. Because the caller supplies
both the endpoint and the key, the draft probe SHALL require the
`settings.manage` permission, unlike the stored-row probe.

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

#### Scenario: edit mode dials the edited endpoint

- **WHEN** the operator changes the base URL in the edit editor and runs probe
- **THEN** the endpoint typed into the editor is queried (with the key typed
  into the editor, if any), not the stored row's endpoint

#### Scenario: automatic probe fills only an empty list

- **WHEN** the operator finishes typing a base URL in an editor whose model
  id list is still empty
- **THEN** the editor may probe that endpoint and fill the list
- **AND** a list the operator has already edited is never replaced by an
  automatic probe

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

#### Scenario: declared facts are the only parameter source

- **WHEN** a provider row declares no `model_facts` for a model
- **THEN** no context window, output cap, or capability is resolved for it
  from a local table or from the model's name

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

### Requirement: Per-model facts

A provider item MAY carry `model_facts`: a JSON object keyed by model id, each
value declaring what the operator asserts about that model — `text`, `vision`,
`video` (booleans) and `context_window`, `max_output_tokens` (token counts).
The field SHALL be optional and additive: `models` remains the ordered array of
plain id strings, a writer that submits only the three legacy fields keeps
working unchanged, and an item that declares nothing is stored and projected
exactly as before (the `model_facts` key is absent from the item).

Validation SHALL be typed and by name: a `model_facts` key that is not one of
the submitted `models` ids SHALL be rejected naming that id; an unknown fact
key SHALL be rejected naming it and the legal keys; the three capability
values SHALL be booleans and the two token counts SHALL be positive integers
(`null` or absent means "not declared"); an entry that declares nothing SHALL
be dropped rather than stored.

Facts are record-and-display only: they SHALL NOT change kernel request
behaviour (no request cap, no history trimming, no attachment gating) and they
SHALL NOT be inferred from a model id or from any local table. The provider
read surface SHALL expose the stored facts per model id (`{}` when none).

An update that omits `model_facts` SHALL preserve the stored facts, pruned to
the ids still present in the submitted `models`; an update that carries
`model_facts` — including an empty object — SHALL replace them wholesale.

#### Scenario: declared facts round-trip to the read surface

- **WHEN** a provider is stored with `models = ["m1"]` and
  `model_facts = {"m1": {"text": true, "vision": true, "context_window": 200000}}`
- **THEN** the provider list row exposes those facts under `model_facts["m1"]`
  and exposes no key material

#### Scenario: a three-field writer is unaffected

- **WHEN** a client creates a provider with only `base_url`, `api_key` and
  `models`
- **THEN** the row is stored and served exactly as before, with no
  `model_facts` entry

#### Scenario: facts for an unknown model id are refused

- **WHEN** a create request carries `model_facts` keyed by an id that is not
  in `models`
- **THEN** the request is rejected with a typed error naming that id, and no
  row is written

#### Scenario: unknown fact key is refused by name

- **WHEN** a create request carries `model_facts = {"m1": {"audio": true}}`
- **THEN** the request is rejected naming `audio` and the legal fact keys, and
  no row is written

#### Scenario: token counts must be positive integers

- **WHEN** a create request carries `context_window: 0` (or a negative,
  fractional, or non-numeric value)
- **THEN** the request is rejected with a typed error naming that field, and
  no row is written

#### Scenario: an entry that declares nothing is dropped

- **WHEN** a create request carries `model_facts = {"m1": {"text": false}}`
- **THEN** the stored item carries no `model_facts` key

#### Scenario: omitted facts are preserved and pruned

- **WHEN** a provider stores facts for `m1` and `m2`, and an update submits
  `models = ["m1"]` without `model_facts`
- **THEN** the facts for `m1` survive and the facts for `m2` are gone

#### Scenario: an explicit empty object clears the facts

- **WHEN** an update submits `model_facts: {}`
- **THEN** the stored facts are removed and the read surface reports `{}`

#### Scenario: facts do not shape requests

- **WHEN** a provider declares `max_output_tokens = 1000` for a model and a
  session runs a turn on that model
- **THEN** the kernel's request is unchanged by that declaration

### Requirement: Model check

The workbench SHALL offer a per-model availability check that answers, in one
action, whether the credential and the model id are correct. The check SHALL
issue exactly one minimal real request — `POST {base_url}/v1/messages` with
body `{"model": <id>, "max_tokens": 1, "messages": [{"role": "user", "content": "ping"}]}`,
the provider's key in `x-api-key` when there is one, and a 5 s timeout — and
SHALL classify the outcome without reading the upstream body:

- 2xx → `ok`; 401 / 403 → `auth` (the key is wrong or not entitled to it);
- 400 / 404 → `model` (the model id does not exist, or the base URL path is
  wrong); 429 → `rate_limited`; any other status → `upstream`;
- a transport error or timeout → `unreachable`.

A check result is a diagnosis, not a request error: it SHALL be answered with
HTTP 200 and `{model, ok, category, status, detail}` (the stored-row route
adds `provider`). Only a malformed request is an error: a missing or blank
`model` is 400, an unknown provider is 404, a row without `base_url` is 400,
and an unreachable state store is 503. The check SHALL persist nothing, SHALL
change no provider field, and SHALL never echo key material or the upstream
response body. The checked model id need not appear in the row's `models`
list — checking an id before storing it is the point.

Two routes SHALL exist. `POST /api/providers/{name}/check` takes `{model}`,
dials the stored row's endpoint with the stored key, and is open to any
authenticated role — it is a read-only dial of the operator's own stored row,
like the stored-row probe. `POST /api/providers/check-draft` takes
`{base_url, api_key?, model}`, dials the endpoint and key the caller supplies,
validates them with the same field rules as a stored row (with `model`
stripped first), persists nothing, creates no row, and SHALL require the
`settings.manage` permission because the caller supplies both the endpoint and
the key. A `fake://` endpoint SHALL answer `category: "fake"` without any
request.

#### Scenario: a correct key and model id report ok

- **WHEN** the operator checks model `m1` on a stored row whose key and
  endpoint are correct
- **THEN** the response is 200 with `ok: true` and `category: "ok"`, and the
  upstream received one `POST /v1/messages` request carrying that model id

#### Scenario: a wrong key reports auth

- **WHEN** the operator checks a model and the upstream answers 401
- **THEN** the response is 200 with `ok: false` and `category: "auth"`, and
  neither the key nor the upstream body appears in it

#### Scenario: a wrong model id reports model

- **WHEN** the operator checks a model id the upstream does not serve and it
  answers 404
- **THEN** the response is 200 with `category: "model"`, and the presentation
  names the model id and the base URL path as the two possible causes

#### Scenario: an unreachable endpoint is not a wrong key

- **WHEN** the endpoint refuses the connection or times out
- **THEN** the response is 200 with `category: "unreachable"` — never `auth`
  or `model`

#### Scenario: checking writes nothing

- **WHEN** a check is run against a stored provider
- **THEN** the stored provider row is byte-for-byte unchanged afterwards

#### Scenario: an unknown provider or a blank model is a request error

- **WHEN** a check names a provider that does not exist, or omits `model`
- **THEN** the response is 404 (unknown provider) or 400 (missing model), and
  no upstream request is made

#### Scenario: a model id outside the stored list can still be checked

- **WHEN** the operator checks an id that the row's `models` list does not
  contain
- **THEN** the check dials the stored endpoint with that id

#### Scenario: the draft check is not a free dial

- **WHEN** a signed-in member calls `POST /api/providers/check-draft`
- **THEN** the request is rejected 403 and no upstream request is made

#### Scenario: a fake row answers without a request

- **WHEN** a check is run against a `fake://` row or draft
- **THEN** the response is 200 with `category: "fake"` and no network request
  is made
