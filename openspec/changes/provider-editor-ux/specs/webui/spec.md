## MODIFIED Requirements

### Requirement: Provider management page

The WebUI settings SHALL provide a provider management page backed by the
core-owned provider store (see `provider-management`), reached through the
WebUI's `/api/providers` surface. It SHALL support: listing providers with
name, base URL, key-configured state, usability with its reason, and the model
id list; creating a provider; editing an existing provider; and deleting a
provider (which MAY ask the operator to confirm). Fetching a provider's
official model list is specified separately by the `Fetch models from the
provider's official base URL` requirement, not here.

A provider item SHALL carry exactly three fields — `base_url`, an optional
`api_key`, and `models` (plain model id strings) — and the page SHALL NOT
offer any other input: no preset choice, no wire protocol, no additional base
URL slots, no model rename map, no `api_key_env` fallback, no per-model
capability tags, and no separate default model. The model list SHALL be
editable as an ordered list of ids — one row per id, with add and remove — and
the editor MAY accept a pasted list that it splits into ids; the first id is
that provider's default model, and the editor SHALL let the operator make any
row the first one. The page SHALL also carry the default selection: marking a
usable provider as the default for new sessions, choosing which of its models
that default pins (written through `PUT /api/provider-defaults`), and
clearing it (`DELETE /api/provider-defaults`).

The editor SHALL label its fields and SHALL validate them in place — a missing
name, a base URL that is neither `http(s)://` nor `fake://`, a real endpoint
without a model id — before the operator submits.

Secret inputs SHALL never be pre-filled, and an empty secret submit SHALL
preserve the stored key. The editor SHALL show whether a key is configured and
SHALL offer an explicit control that clears the stored key (submitting
`api_key: null`), never leaving a blank field to mean "clear". The editor
SHALL NOT submit a row whose base URL host differs from the stored row's while
the key field is blank and a stored key exists: the operator SHALL supply a key
for the new endpoint or clear the stored key explicitly. Mutations SHALL
surface their errors (duplicate, validation, unavailable) in the page.

#### Scenario: create carries the three fields

- **WHEN** the user creates provider `alpha` entering a base URL, an API key,
  and the model ids `m1`, `m2`
- **THEN** the create request carries exactly `name`, `base_url`, `api_key`
  and `models`, and the provider appears in the list

#### Scenario: model rows submit an ordered array

- **WHEN** the operator enters the model ids `m1` and `m2` as two rows and
  makes `m2` the first row
- **THEN** the submitted `models` array is `["m2", "m1"]` in that order

#### Scenario: edit keeps the stored key on an empty submit

- **WHEN** the user edits a provider and submits with the API key field left
  empty
- **THEN** the stored key is unchanged and no key material was rendered

#### Scenario: explicit clear-key control removes the key

- **WHEN** the user edits a provider that has a stored key and uses the
  editor's clear-key control
- **THEN** the request carries `api_key: null`, the stored key is removed, and
  the row reports `未配置`

#### Scenario: host change with a stored key needs an explicit choice

- **WHEN** the user changes the base URL to a different host, leaves the key
  field blank, and tries to save a row that still has a stored key
- **THEN** the editor does not submit; it states that the stored key is not
  carried to the new endpoint and asks for a key or an explicit clear

#### Scenario: unusable row is marked

- **WHEN** a stored provider cannot serve turns
- **THEN** the row shows an unusable mark with the stated reason, and cannot
  be made the default

#### Scenario: default selection is writable from the page

- **WHEN** the user marks a usable provider as the default and later clears it
- **THEN** the selection is written through `/api/provider-defaults` and the
  page header reflects the stored value

#### Scenario: delete reflects immediately

- **WHEN** the user deletes provider `alpha` from the page
- **THEN** the provider disappears from the list without a page reload

### Requirement: Fetch models from the provider's official base URL

The WebUI provider surface SHALL offer a fetch action that retrieves the model ids the
provider's base URL currently serves (`GET {base_url}/v1/models`). The action SHALL live
inside the provider editor's models block — the provider row SHALL NOT carry a fetch
button. It SHALL be available while editing a provider whose base URL is set, and SHALL
be hidden when there is none. Fetching SHALL persist nothing by itself: the returned ids
replace the editor's in-memory model id list wholesale (deduplicated, order preserved),
and the replacement reaches the stored provider only through the editor's normal save. A
failed fetch SHALL leave the editor's model list untouched and report the sanitized
reason; a failure SHALL NOT be presented as an empty successful list.

The fetch SHALL dial the endpoint currently in the editor. In create mode, before any
provider row exists, that is the base URL typed into the editor (with the typed key when
there is one) through the draft probe route. In edit mode it is the typed base URL and
typed key whenever either differs from the stored row — again through the draft probe
route — and the stored row's endpoint (with the stored key) only when the editor still
shows the stored base URL and no key was typed. Either way the result follows the same
rules: nothing is persisted, the draft is replaced wholesale, and cancelling discards it.

The editor MAY run the fetch without an explicit click while its model id list is still
empty; such an automatic fetch SHALL NOT replace a list the operator has already edited,
and its failure SHALL be reported as a hint rather than as an error state.

#### Scenario: fetch lists the official model ids

- **WHEN** the operator opens the provider editor and runs fetch on a provider whose
  base URL serves a model list
- **THEN** the returned ids replace the editor's in-memory model list, and the
  provider's stored data is unchanged until the operator saves the editor

#### Scenario: create mode fetches from the unsaved base URL

- **WHEN** the operator fills a base URL in the create editor and runs fetch
- **THEN** the ids served by that base URL replace the editor's draft model list, and no
  provider row exists until the operator saves the editor

#### Scenario: edit mode fetches from the edited base URL

- **WHEN** the operator changes the base URL in the edit editor and runs fetch
- **THEN** the ids served by the edited base URL replace the editor's model list, and
  the stored row's endpoint is not dialed

#### Scenario: automatic fetch fills only an empty list

- **WHEN** the operator finishes typing a base URL in an editor whose model list is
  still empty
- **THEN** the editor may fetch from that endpoint and fill the list
- **AND** a list the operator has already edited is never replaced by an automatic
  fetch

#### Scenario: fetch lists the official model ids into the editor

- **WHEN** the operator opens the provider editor and runs fetch on a provider whose
  base URL serves model ids `m1`, `m2`
- **THEN** the editor's model list is replaced by `m1`, `m2`, and the provider's
  stored data is unchanged until the operator saves the editor

#### Scenario: saving a fetched list stores it

- **WHEN** a fetch returns model ids and the operator saves the editor
- **THEN** the fetched ids become the provider's stored model list through the ordinary
  editor save, with no invented parameters

#### Scenario: cancelling the editor discards the fetch

- **WHEN** the operator runs fetch and then closes the editor without saving
- **THEN** the provider's stored model list is unchanged

#### Scenario: no base URL means no fetch entry

- **WHEN** a provider has no base URL
- **THEN** the editor renders no fetch action for it

#### Scenario: failure is reported honestly

- **WHEN** the upstream fetch fails
- **THEN** the editor's model list keeps its prior content and the surface shows the
  sanitized reason, not an empty list presented as success
