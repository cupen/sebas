# Spec Delta

## MODIFIED Requirements

### Requirement: Provider management page

The WebUI settings SHALL provide a provider management page backed by the
core-owned provider store (see `provider-management`), reached through the
WebUI's `/api/providers` surface. It SHALL support: listing providers with
name, preset-or-custom mark, base URL slots, key-configured state, kernel
availability, and each model entry's capability tags; creating a provider
either from a preset or as custom; editing an existing provider; and deleting
a provider. Fetching a provider's official model list is specified separately
by the `Fetch models from the provider's official base URL` requirement, not
here.

The editor SHALL be one form whose field set follows the preset selection.
With a preset selected it SHALL offer the instance name (defaulting to the
preset name), the API key, and the default model only; it SHALL NOT render
a base URL input, the model entries, or a protocol input. Without a preset
it SHALL offer the instance name, the API key, one base URL input, the model
entries, the default model, and — behind an Advanced disclosure collapsed by
default — `api_key_env`. That single base URL SHALL be the Anthropic Messages
endpoint the built-in kernel dials, and it SHALL be stored as
`base_url_anthropic`; the two OpenAI base URL slots SHALL NOT be user inputs,
and a save SHALL leave their stored values unchanged. The editor SHALL offer
at most one base URL per provider: a second protocol surface requires a second
provider row. The model rename map
SHALL NOT be a user input, and a save SHALL leave it as stored. The editor
SHALL NOT offer a protocol input.

The model list SHALL be a dynamic form: one row per entry the operator may
add to and remove from freely, each entry carrying an id and its capability
tags (`text` implicit, with `vision`, `audio`, and `video` selectable). The
list SHALL be editable for custom providers; a preset-derived provider's
editor SHALL NOT offer it. The Models block SHALL carry the fetch action that
reads the model list from the editor's base URL.

The default model control SHALL offer the editor's current model entries (the
preset's code-table entries for a preset-derived provider) plus a free-text
value; an empty value SHALL mean the first model entry.

The editor and every store-backed provider row SHALL report whether the
built-in `sebas` kernel can resolve that provider, naming the missing piece.
A `config.toml` seed row is a read-only projection that carries no credential
state, so it carries no such report. This report SHALL NOT block saving.

The editor SHALL render a control that stores a provider with
`protocol = "fake"` only while the workbench reports the fake entry as enabled
(see `fake-provider-upstream`).

Secret inputs SHALL never be pre-filled, and an empty secret submit SHALL
preserve the stored key. Mutations SHALL surface their errors (duplicate,
validation, unavailable) in the page. Choosing an option inside any select
control of the provider editor SHALL NOT close the editor. A submit SHALL be
rejected only for a missing or duplicate instance name.

#### Scenario: preset-derived provider shows read-only URLs

- **WHEN** the user opens provider `glm` (preset-derived) for editing
- **THEN** the editor offers the instance name, the API key, and the default
  model only; neither the base URL slots nor the model entries are rendered,
  while the provider row keeps showing the preset's code-owned URLs read-only

#### Scenario: create from preset

- **WHEN** the user creates a provider from preset `glm` entering an API key
  and a default model
- **THEN** the create request carries the preset selection, the key, and the
  default model, but no base URL fields and no model entries, and the provider
  appears in the list

#### Scenario: custom provider full editing

- **WHEN** the user creates a custom provider filling the single base URL
- **THEN** the create succeeds and the edit form exposes that same single base
  URL input for later adjustment

#### Scenario: probe from the page

- **WHEN** the user runs a fetch on a provider with a usable base URL
- **THEN** the page shows the returned model ids without leaving the page

#### Scenario: delete reflects immediately

- **WHEN** the user deletes provider `alpha` from the page
- **THEN** the provider disappears from the list without a page reload

#### Scenario: preset instance name defaults without input

- **WHEN** the user creates from preset `glm` without opening the Advanced
  disclosure
- **THEN** the provider is stored under the name `glm`, and renaming it is
  the only path to a second instance of the same preset

#### Scenario: custom provider minimal input

- **WHEN** the user creates a custom provider entering only an instance name
- **THEN** the create succeeds with warnings about the missing endpoint and
  credential, without the operator opening the Advanced disclosure

#### Scenario: advanced section collapsed by default

- **WHEN** the custom provider editor opens, in create or edit mode
- **THEN** `api_key_env` is behind a collapsed disclosure and is not submitted
  as a user-entered value unless the operator opens it, and a preset-derived
  editor offers no `api_key_env` input at all

#### Scenario: openai slots are preserved and not offered

- **WHEN** the user saves a custom provider that stores OpenAI base URL slots
- **THEN** those slots keep their stored values and the editor offers no input
  for them

#### Scenario: multiple model entries with capability tags

- **WHEN** the user adds several model entries to a custom provider and marks
  one as `vision`
- **THEN** the list preserves order, that entry carries `vision` alongside
  the implicit `text`, and the others carry `text` alone

#### Scenario: model list is editable for a custom provider

- **WHEN** the user adds a model entry to a custom provider
- **THEN** the entry is stored on that provider without altering any preset's
  code-table data

#### Scenario: model list is editable for a preset-derived provider

- **WHEN** an API client adds a model entry to a preset-derived provider
- **THEN** the entry is stored on that provider without altering the preset's
  code-table data, and the settings editor keeps offering no model-list input
  for that provider

#### Scenario: preset-derived model list stays as stored

- **WHEN** the user saves a preset-derived provider after changing only its
  default model
- **THEN** the provider's stored model list is unchanged

#### Scenario: one base URL per provider

- **WHEN** the operator opens the custom provider editor
- **THEN** exactly one base URL input is rendered, and adding a second protocol
  surface means creating a second provider row

#### Scenario: kernel availability is reported

- **WHEN** a custom provider has no Anthropic base URL
- **THEN** the editor and the provider row both report that the built-in
  kernel cannot resolve it, naming the missing endpoint, and the provider can
  still be saved

#### Scenario: selecting an option does not close the editor

- **WHEN** the user picks a preset, a default model, or a capability tag
  inside the provider editor
- **THEN** the editor stays open and the chosen value is retained

#### Scenario: secret is preserved on empty submit

- **WHEN** the user edits a provider and submits with the API key field left
  empty
- **THEN** the stored key is unchanged and no key material was rendered

### Requirement: Fetch models from the provider's official base URL

The WebUI provider surface SHALL offer a fetch action that retrieves the model ids the
provider's official base URL currently serves. The action SHALL live inside the
provider editor, next to the Models block heading — the provider row SHALL NOT carry
a fetch button. It SHALL read the model list from the editor's single base URL
(`{base_url}/v1/models`) and be available while creating as well as while editing:
while creating it dials the editor's unsaved base URL with the editor's unsaved
plain-text API key, and in edit mode it dials the stored provider row (its stored
slots and resolved key), so an unsaved URL edit applies to the fetch only after a
save. It SHALL be offered for preset-derived providers as a connectivity check —
while creating, only when the preset's code-table Anthropic URL exists. It
SHALL be hidden when the provider has no usable base URL; an in-process fake row
has no upstream but keeps the fetch entry, which answers from the scenario
catalogue. Only some vendors serve that
endpoint, so a fetch failure SHALL leave the editor's model list untouched and report
the sanitized reason; a failure SHALL NOT be presented as an empty successful list.
Fetching SHALL persist nothing by itself: the returned ids replace the editor's in-memory model
list wholesale (deduplicated by id; an existing entry whose id also appears in the
fetched list keeps its manually assigned capability tags), and the replacement reaches
the stored provider only through the editor's normal save. For a preset-derived
provider, whose editor exposes no model list, the fetch SHALL report the upstream model
count and SHALL NOT modify any list.

#### Scenario: fetch lists the official model ids

- **WHEN** the operator opens the provider editor and runs fetch on a provider whose
  base URL serves a model list
- **THEN** the returned ids replace the editor's in-memory model list, and the
  provider's stored data is unchanged until the operator saves the editor

#### Scenario: fetch lists the official model ids into the editor

- **WHEN** the operator opens the provider editor and runs fetch on a provider whose
  base URL serves model ids `m1`, `m2`
- **THEN** the editor's model list is replaced by `m1`, `m2`, and the provider's
  stored data is unchanged until the operator saves the editor

#### Scenario: fetch dials the editor base URL

- **WHEN** the operator runs fetch on a custom provider whose base URL is `https://x`
- **THEN** the workbench issues a single GET to `https://x/v1/models` carrying the
  provider's resolved key

#### Scenario: fetch before the provider is stored

- **WHEN** the operator runs fetch from the create editor for a provider that is not
  yet stored
- **THEN** the editor's model list is replaced by the returned ids and no provider is
  written

#### Scenario: picking a fetched model edits the list

- **WHEN** a fetch returns model ids and the operator saves the editor
- **THEN** the fetched ids join the provider's stored model list through the ordinary
  editor save, each with the implicit text capability and no invented parameters

#### Scenario: picking tags is preserved for surviving ids

- **WHEN** the editor lists model `m1` tagged `vision` and a fetch returns `m1`, `m2`
- **THEN** after the replacement `m1` still carries its `vision` tag and `m2` starts
  with no capability tags beyond the implicit text capability

#### Scenario: preset-derived fetch is a connectivity check

- **WHEN** the operator runs fetch on a preset-derived provider
- **THEN** the editor reports the upstream model count, no model list changes, and the
  provider's stored data is unchanged

#### Scenario: cancelling the editor discards the fetch

- **WHEN** the operator runs fetch and then closes the editor without saving
- **THEN** the provider's stored model list is unchanged

#### Scenario: no base URL means no fetch entry

- **WHEN** a provider has no usable base URL
- **THEN** the editor renders no fetch action for it

#### Scenario: failure is reported honestly

- **WHEN** the upstream fetch fails
- **THEN** the editor's model list keeps its prior content and the surface shows the
  sanitized reason, not an empty list presented as success

#### Scenario: edit-mode fetch dials the stored row

- **WHEN** the operator edits a stored provider, changes its base URL without
  saving, and runs fetch
- **THEN** the workbench probes the stored row — its stored slots and resolved
  key — and the edited URL applies to the fetch only after a save

#### Scenario: fake row keeps its fetch entry

- **WHEN** the editor's fake control is enabled, so the draft has no base URL
- **THEN** the fetch entry stays available and answers from the scenario model
  catalogue without any upstream request

## ADDED Requirements

### Requirement: Draft probe route

The WebUI SHALL serve `POST /api/providers/probe-draft` from the workbench process: it
probes an endpoint and credential supplied in the request body, returns the model ids,
and persists nothing. The request body SHALL carry the endpoint, an optional
plain-text key, and an optional protocol; the route SHALL authenticate only with that
plain-text key and SHALL NOT resolve any environment variable named by the client.
The route SHALL be POST-only under the same origin check as the
other provider mutations, SHALL be ungated like `POST /api/providers/{name}/probe`,
SHALL never echo key material, and SHALL report a sanitized reason on failure.

#### Scenario: draft probe answers without storing

- **WHEN** a client posts an Anthropic base URL and a key to the draft probe route
- **THEN** the response lists the upstream model ids and no provider field is written

#### Scenario: draft probe is post-only and origin-checked

- **WHEN** a GET hits the draft probe route, or a POST carries a non-loopback origin
- **THEN** the response is 405 for the GET and 403 for the foreign origin

#### Scenario: draft probe failure is sanitized

- **WHEN** the upstream the draft probe dials is unreachable
- **THEN** the response carries the sanitized reason and no key material

#### Scenario: draft probe without a key

- **WHEN** the request body carries no key
- **THEN** the upstream request carries no authorization header

#### Scenario: draft probe never resolves a client-named environment variable

- **WHEN** a client posts a base URL together with an `api_key_env` name to the
  draft probe route
- **THEN** the upstream request carries no authorization header derived from that
  name, and no value from the workbench process environment leaves the workbench
