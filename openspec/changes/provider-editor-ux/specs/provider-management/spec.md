## MODIFIED Requirements

### Requirement: Provider CRUD forms

The create/edit form SHALL capture exactly: the provider name, the base URL
(`base_url`), the API key (secret input, optional), and the model id list
(`models`, an ordered list of model ids). No other input SHALL exist: no preset
selection, no wire protocol, no additional base URL slots, no model rename
map, no `api_key_env` fallback, no per-model capability tags, and no separate
default model field — the first model id in the list is that provider's
default model. The editor MAY present `models` as one row per id and MAY
accept a pasted list (newline- or comma-separated) that it splits into ids;
what it submits is always the ordered id array, never a blob the server has
to parse. A submit carrying a name matching an existing provider updates it;
with an unknown name it inserts it. Deleting a provider SHALL record a
tombstone and clear the default selection if it pointed at the deleted
provider.

The name identifies the row rather than the item: it travels as the resource
key (the request body's `name` on create, the path on update, where a body
`name` is ignored), and the server SHALL strip it before validating the item
and SHALL reject an item carrying any field outside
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
the stored key rather than clearing it. An operator SHALL be able to clear a
stored key explicitly: an update carrying `api_key: null` removes the stored
key, while an omitted, empty, or whitespace-only `api_key` preserves it — a
blank field is never a clear, and a whitespace-only field is not a clear
either. The plaintext key in the state store is the only key source — the
contract carries no environment-variable reference.

#### Scenario: masked display

- **WHEN** the provider list entry for `alpha` (which has an API key)
  renders
- **THEN** it shows `API Key: 已配置` and no key material

#### Scenario: empty submit preserves key

- **WHEN** the user edits provider `alpha` and submits the form with the API
  key field left empty
- **THEN** the stored API key is unchanged

#### Scenario: whitespace-only submit preserves key

- **WHEN** the user edits provider `alpha` and submits an API key field that
  contains only spaces
- **THEN** the stored API key is unchanged and no key material was rendered

#### Scenario: explicit null clears the stored key

- **WHEN** the user edits provider `alpha` and submits `api_key: null`
- **THEN** the stored API key is removed and the row reports `未配置`

#### Scenario: anonymous row is not a missing key

- **WHEN** a provider is stored without an API key
- **THEN** the row shows `未配置` and resolves as anonymous access, without
  an error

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

#### Scenario: key material never reaches the result

- **WHEN** the probe succeeds or fails
- **THEN** neither the result presentation nor the error text contains the
  provider's key

#### Scenario: fake provider probe answers from the scenario catalogue

- **WHEN** the operator probes a provider row with `base_url = "fake://"`
- **THEN** the result lists the scenario models and no upstream request is
  made
- **AND** the row needs neither an endpoint nor a key to be probed
