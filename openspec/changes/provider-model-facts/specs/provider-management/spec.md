## MODIFIED Requirements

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

## ADDED Requirements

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
