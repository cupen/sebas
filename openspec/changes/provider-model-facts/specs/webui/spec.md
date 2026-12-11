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

A provider item SHALL carry exactly four fields — `base_url`, an optional
`api_key`, `models` (plain model id strings), and the optional `model_facts`
map (see `provider-management`'s `Per-model facts`) — and the page SHALL NOT
offer any other input: no preset choice, no wire protocol, no additional base
URL slots, no model rename map, no `api_key_env` fallback, and no separate
default model. The model list SHALL be editable as an ordered list of ids —
one row per id, with add and remove — and the editor MAY accept a pasted list
that it splits into ids; the first id is that provider's default model, and
the editor SHALL let the operator make any row the first one. Each model row
SHALL offer the per-model facts controls — the `text` / `vision` / `video`
capability toggles and the context-window and max-output token fields — and
SHALL offer a per-model check control that runs the availability check
specified by `provider-management`'s `Model check`. The page SHALL also carry
the default selection: marking a usable provider as the default for new
sessions, choosing which of its models that default pins (written through
`PUT /api/provider-defaults`), and clearing it
(`DELETE /api/provider-defaults`).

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

The check control SHALL dial what the editor currently shows, following the
same rule as the fetch action: in edit mode, when the base URL is unchanged
and no key was typed, it SHALL use the stored-row check route (which carries
the stored key); otherwise — create mode, a changed endpoint, a typed key, or
an explicit clear — it SHALL use the draft check route with the form's
endpoint and typed key. It SHALL be disabled while the row's model id is
blank and SHALL report an unusable endpoint in place instead of dialing. A
check result is a diagnosis: the editor SHALL render the category and its
short explanation next to the row (never as a page-level error), and SHALL
discard a result as soon as anything it was derived from changes — the row's
model id, the base URL, the API key, the explicit clear control, or the row
structure (add, remove, promote, split). The editor SHALL always submit
`model_facts` explicitly, so that removing a declaration clears it.

#### Scenario: create carries the three fields

- **WHEN** the user creates provider `alpha` entering a base URL, an API key,
  and the model ids `m1`, `m2`
- **THEN** the create request carries `name`, `base_url`, `api_key` and
  `models` — plus `model_facts`, empty when nothing is declared — and the
  provider appears in the list

#### Scenario: model rows submit an ordered array

- **WHEN** the operator enters the model ids `m1` and `m2` as two rows and
  makes `m2` the first row
- **THEN** the submitted `models` array is `["m2", "m1"]` in that order

#### Scenario: row facts are declared and submitted per model

- **WHEN** the operator turns on `vision` for `m1`, fills a context window and
  a max output for `m1`, leaves `m2` untouched, and saves
- **THEN** the submitted `model_facts` carries an entry for `m1` only, with
  the declared capability and token counts

#### Scenario: stored facts come back into the editor

- **WHEN** the operator reopens the editor of a provider that stores facts
  for `m1`
- **THEN** `m1`'s row shows the stored capability toggles pressed and the
  stored token counts filled in

#### Scenario: the check control reports the category in place

- **WHEN** the operator presses the check control on a row whose model id is
  `m1`
- **THEN** the editor shows the returned category and its short explanation
  next to that row, and no page-level error appears

#### Scenario: an edited input invalidates the check result

- **WHEN** a check result is shown for a row and the operator edits that row's
  model id, the base URL, or the API key
- **THEN** the result is discarded

#### Scenario: the check control is disabled for a blank row

- **WHEN** a model row has no model id yet
- **THEN** its check control is disabled and no request is made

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
