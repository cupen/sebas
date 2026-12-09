# Spec Delta

## Purpose

Defines the `sebas shell` control panel: a scriptable, non-interactive command
group in the `sebas` binary that drives an already-running workbench over its
HTTP JSON API — session, project, approval and task verbs, read-only
operations views, address discovery, authentication, and the output and
exit-code contracts scripts depend on.

## ADDED Requirements

### Requirement: Scriptable verbs, no interactive layer

`sebas shell` SHALL consist of non-interactive verbs only. Every invocation SHALL run to completion without prompting: no confirmation dialogs, no interactive pickers, no REPL. A verb group invoked without one of its subcommands SHALL be a usage error.

#### Scenario: A destructive verb runs without confirmation

- **WHEN** the operator runs `sebas shell sessions close <session>`
- **THEN** the request is sent and the process exits without asking for confirmation, even on a terminal

#### Scenario: A group without a subcommand is a usage error

- **WHEN** the operator runs `sebas shell sessions`
- **THEN** the CLI prints a usage error naming the available subcommands and exits 2; it does not open a prompt

### Requirement: The shell is an HTTP client of a running workbench

`sebas shell` SHALL drive an already-running workbench over its HTTP JSON API. It SHALL NOT start, stop, restart or supervise a workbench process, SHALL NOT open any state database, and SHALL NOT create or modify any file under the sebas home or the workspace.

#### Scenario: No workbench is running

- **WHEN** a `sebas shell` verb is invoked and nothing answers at the resolved address
- **THEN** the process prints the address it tried on stderr, exits 4, starts nothing, and leaves no file behind

#### Scenario: The workbench is unaffected by the client

- **WHEN** a `sebas shell` verb completes
- **THEN** the client process has exited while the workbench process and its sessions keep running

### Requirement: Address discovery

The target address SHALL be resolved in this order: the `--url` flag, the `SEBAS_SHELL_URL` environment variable, `[service.webui] host` and `port` of the configuration file selected by `-c`/`--config`, then the built-in default `127.0.0.1:9797`. The host SHALL be an IP literal or `localhost`; any other host name SHALL be refused before a request is made.

#### Scenario: Default address

- **WHEN** no flag, environment variable or configured `[service.webui]` address is present
- **THEN** the client targets `http://127.0.0.1:9797`

#### Scenario: The environment variable beats the configuration

- **WHEN** `SEBAS_SHELL_URL` is set and the configuration file names another port
- **THEN** the client targets `SEBAS_SHELL_URL`

#### Scenario: A DNS host name is refused

- **WHEN** the resolved host is a name other than `localhost`
- **THEN** the CLI exits 2 with a message naming the host and the IP-literal rule; no request is sent

### Requirement: Authentication follows the workbench mode

The client SHALL authenticate as the workbench's mode requires: no auth mode — no credentials; `token` mode — `SEBAS_WEBUI_TOKEN` as a bearer token; `rbac` mode — one login per process with `SEBAS_SHELL_USER` and `SEBAS_SHELL_PASSWORD` (or `--user` with `--password-stdin`), keeping the session cookie in memory. Credentials SHALL NOT appear in argv or on disk. A 401 or 403 SHALL exit 5.

#### Scenario: Token mode

- **WHEN** the workbench runs in `token` mode and `SEBAS_WEBUI_TOKEN` holds the token
- **THEN** every request carries the bearer token and the verb succeeds

#### Scenario: RBAC mode logs in once

- **WHEN** the workbench runs in `rbac` mode and `SEBAS_SHELL_USER` / `SEBAS_SHELL_PASSWORD` are set
- **THEN** the client logs in once, reuses the returned cookie for the remaining requests of that process, and the verb succeeds

#### Scenario: A rejected credential names the mode

- **WHEN** the server answers 401
- **THEN** the CLI exits 5 and stderr names the auth mode the workbench reports and the environment variables that satisfy it

#### Scenario: No password flag exists

- **WHEN** the operator looks for a way to pass a password on the command line
- **THEN** the only password inputs are `SEBAS_SHELL_PASSWORD` and `--password-stdin`

### Requirement: Output contract

Every verb SHALL write its data to stdout and its diagnostics to stderr. The default rendering SHALL be human-readable; with `--json` the verb SHALL print the server's JSON response verbatim. Nothing other than data SHALL be written to stdout.

#### Scenario: JSON is passed through verbatim

- **WHEN** a verb runs with `--json`
- **THEN** stdout carries the server's JSON document unchanged and human-readable formatting is suppressed

#### Scenario: Diagnostics stay off stdout

- **WHEN** a verb prints a notice, for example the project it resolved
- **THEN** the notice goes to stderr and stdout carries only the verb's data

### Requirement: Exit codes

The process SHALL exit 0 on success, 1 when the workbench rejects the request or the verb fails, 2 on a usage error, 3 when a waited turn is parked on an approval, 4 when the workbench is unreachable, 5 on an authentication or authorization failure, and 6 when a wait exceeds its timeout.

#### Scenario: A typed rejection exits 1

- **WHEN** the server answers a request with 400, 404, 409 or 503
- **THEN** the CLI prints the server's message on stderr and exits 1

#### Scenario: An unreachable workbench exits 4

- **WHEN** the connection to the resolved address fails
- **THEN** the CLI exits 4

### Requirement: Verb surface

The group SHALL provide process read-only verbs (`status`, `about`, `env`, `whoami`), project and directory verbs, session verbs, approval verbs, task-center verbs, and read-only operations verbs (archive, usage, providers, agents, skills). It SHALL NOT provide process lifecycle control, provider writes, agent writes or install, skills delete or sync, user management, settings writes, or a WebSocket subscription. An unknown verb SHALL be a usage error.

#### Scenario: A covered verb exists

- **WHEN** the operator runs `sebas shell sessions list --json`
- **THEN** the session list is printed as the server's JSON

#### Scenario: An uncovered surface is not reachable

- **WHEN** the operator runs `sebas shell providers create …`, `sebas shell users list` or `sebas shell start`
- **THEN** the CLI reports an unknown subcommand and exits 2; no request is sent

#### Scenario: The nested status verb does not revive the retired stub

- **WHEN** the operator runs `sebas shell status`
- **THEN** the shell group's own read-only status verb answers, while the retired top-level `sebas status` stays refused

### Requirement: Session addressing

A `<session>` positional SHALL accept the encoded session key, the bare channel reference, or the agent session id in full or as a unique prefix. The client SHALL resolve it against the session list: an ambiguous prefix SHALL be a usage error listing the candidates, and an unknown session SHALL exit 1. `--focused` SHALL address the workbench's currently focused session.

#### Scenario: A bare reference resolves

- **WHEN** the operator passes a session's channel reference
- **THEN** the client resolves it to that session's encoded key and addresses it

#### Scenario: An ambiguous prefix is refused

- **WHEN** a session-id prefix matches more than one session
- **THEN** the CLI exits 2 and lists the matching sessions with their keys

#### Scenario: The focused session is addressable without a key

- **WHEN** a session verb runs with `--focused` and a session is focused
- **THEN** that session is addressed; when none is focused the CLI exits 1

### Requirement: Project resolution for session creation

When a session is created, the project SHALL be resolved in this order: an explicit `--project <id|path>`; otherwise the nearest registered ancestor of the canonical current directory (only for a loopback target); otherwise the canonical current directory itself, registered through the project-registration endpoint. `--no-register` SHALL disable the last step. A rejection from the server's registration gates SHALL be reported verbatim.

#### Scenario: A registered ancestor is reused

- **WHEN** the current directory is inside a registered project and no `--project` is given
- **THEN** the session is created in that project and nothing is registered

#### Scenario: An unregistered directory is registered

- **WHEN** the current directory is inside no registered project and `--no-register` is absent
- **THEN** the client registers the current directory itself, creates the session in it, and prints one stderr line naming the project and its path

#### Scenario: A registration gate rejects the directory

- **WHEN** the server refuses the registration because the directory is outside the workspace root, is a system directory, is missing, or is not a directory
- **THEN** the CLI prints the server's message and exits 1; no session is created

#### Scenario: Registration is opted out

- **WHEN** `--no-register` is given and the current directory resolves to no registered project
- **THEN** the CLI exits 2 without registering anything

#### Scenario: A remote target needs an explicit project

- **WHEN** the resolved address is not a loopback address and no `--project` is given
- **THEN** the CLI exits 2 and asks for `--project <id>`

### Requirement: Agent default chain

When a session is created, the agent SHALL be resolved in this order: an explicit `--agent`, the resolved project's `default_agent`, then the workbench's default agent kind. The resolved id SHALL be validated against the agent catalogue: an unknown id SHALL be a usage error naming the catalogue's ids, and an unreachable catalogue SHALL only warn.

#### Scenario: The project default wins over the workbench default

- **WHEN** no `--agent` is given and the project row names a default agent
- **THEN** the session is created with that agent

#### Scenario: An unknown agent is refused

- **WHEN** `--agent nope` is given and the catalogue does not contain `nope`
- **THEN** the CLI exits 2 and names the ids the catalogue does contain

#### Scenario: An unreachable catalogue only warns

- **WHEN** the agent catalogue request fails
- **THEN** the CLI warns on stderr and creates the session with the resolved id

### Requirement: Session creation defaults to permission mode auto

`sebas shell new` and `sebas shell sessions create` SHALL send permission mode `auto` on the wire unless `--mode` names another of `ask`, `edit`, `allow`, `auto`; an unknown mode word SHALL be a usage error. The verb's help SHALL state that only the built-in `sebas` kernel honors the four modes and that a generic ACP agent may ignore them. Sending a message SHALL NOT change a session's mode.

#### Scenario: The default mode is written on the wire

- **WHEN** a session is created without `--mode`
- **THEN** the create request carries `mode: "auto"`

#### Scenario: An explicit mode overrides the default

- **WHEN** `--mode ask` is given
- **THEN** the create request carries `mode: "ask"`

#### Scenario: An unknown mode word is refused

- **WHEN** `--mode yolo` is given
- **THEN** the CLI exits 2 and names the four legal words

#### Scenario: A message leaves the mode alone

- **WHEN** a message is sent to a session whose mode is `ask`
- **THEN** the session's mode is unchanged

### Requirement: The new verb creates a session and sends the first message

`sebas shell new` SHALL create a session whose first message is the given prompt, using the resolved project, agent and mode, and SHALL accept `--model` and `--task`. Without `--wait` it SHALL print only the session's channel reference; with `--json` it SHALL print the server's create response. A prompt of `-` SHALL be read from standard input. `sebas shell sessions create` SHALL share the same parameters and defaults.

#### Scenario: Only the reference is printed

- **WHEN** `sebas shell new "browse this project"` succeeds without `--wait`
- **THEN** stdout carries exactly the session's reference on one line and nothing else

#### Scenario: The prompt can come from stdin

- **WHEN** the prompt argument is `-`
- **THEN** the prompt text is read from standard input and used as the first message

#### Scenario: JSON output carries the create response

- **WHEN** `--json` is given
- **THEN** stdout carries the server's create response verbatim

#### Scenario: The create verb shares the defaults

- **WHEN** `sebas shell sessions create "…" --project <id>` runs without `--mode` or `--agent`
- **THEN** the same mode and agent defaults apply as for `new`

#### Scenario: Waiting on a placeholder is a usage error

- **WHEN** `sessions create --wait` runs without a prompt
- **THEN** the CLI exits 2; a zero-turn placeholder has no first turn to wait for

### Requirement: Sending a message is fire-and-forget unless waiting

`sebas shell message <session> <text>` SHALL return as soon as the workbench accepts the submission and SHALL NOT report the turn's outcome. With `--wait` the client SHALL poll the session detail with an incremental cursor until the turn is no longer engaged, no submission is queued, and no approval is pending; it SHALL print every entry appended since the message — including the first entry of an empty transcript — and map the terminal phase to the exit code.

#### Scenario: Fire-and-forget returns on acceptance

- **WHEN** a message is sent without `--wait`
- **THEN** the process exits 0 once the server accepts the submission, while the turn may still be running

#### Scenario: A completed turn exits 0

- **WHEN** `--wait` is given and the turn reaches the done phase
- **THEN** the transcript entries appended since the message are printed and the process exits 0

#### Scenario: A queued message keeps the wait open

- **WHEN** `--wait` is given and the session still holds queued submissions that have not started
- **THEN** the client keeps polling; it does not report the turn as settled while the message is queued

#### Scenario: The first entry of an empty transcript is printed

- **WHEN** `--wait` runs on a session whose transcript was empty before the message
- **THEN** the submitted message itself, the entry at position 0, is among the printed entries

#### Scenario: A failed turn exits 1

- **WHEN** `--wait` is given and the turn reaches the failed phase
- **THEN** the process prints the failure on stderr and exits 1

#### Scenario: A parked approval exits 3

- **WHEN** `--wait` is given and the turn parks on an approval request
- **THEN** the process prints the request id, tool name and arguments on stderr and exits 3; it does not answer the request

#### Scenario: A wait that never settles exits 6

- **WHEN** `--wait` is given and the turn has not settled when `--timeout` (default 600 seconds) expires
- **THEN** the process exits 6

### Requirement: Watching a session streams NDJSON frames

`sebas shell watch <session>` SHALL poll the session detail and its approvals and write one JSON object per line to stdout for each new transcript entry, each phase change, and each approval that appears or disappears. With `--until done` it SHALL block until the session reaches that phase. It SHALL stop when the session reaches a terminal phase — exit 0 for `done`, exit 1 for `failed` or `dormant` — or no longer exists (exit 0).

#### Scenario: Frames are one JSON object per line

- **WHEN** a watched session appends entries and changes phase
- **THEN** stdout carries one JSON object per line for each new entry and each phase change, in order

#### Scenario: Blocking until done

- **WHEN** `watch --until done` runs on a session with a turn in flight
- **THEN** the process keeps printing frames and exits 0 when the session reaches the done phase

#### Scenario: The session disappears

- **WHEN** the watched session is closed while it is being watched
- **THEN** the process stops and exits 0

#### Scenario: A failed terminal phase exits 1

- **WHEN** a watched session reaches the failed phase
- **THEN** the process stops and exits 1

### Requirement: Reads never move the focused-session pointer

Every session-detail read the client issues SHALL carry `focus=0`, so that reading a session through the CLI leaves the workbench's focused-session pointer unchanged. Session creation SHALL keep the server's own focus behavior.

#### Scenario: Showing a session leaves focus alone

- **WHEN** the operator runs `sebas shell sessions show <session>` while another session is focused
- **THEN** the focused-session pointer is unchanged

### Requirement: Approval verbs

`sebas shell approvals list <session>` SHALL print the session's pending approval requests. `sebas shell approvals answer <request-id> <allow_once|allow_session|deny>` SHALL deliver that decision and report it as delivered, not as effective. An unknown or already answered request id SHALL exit 1 with the server's message.

#### Scenario: Listing parked approvals

- **WHEN** a session has parked approval requests
- **THEN** `approvals list` prints each request with its id, tool name and arguments

#### Scenario: Answering reports delivery only

- **WHEN** `approvals answer <id> allow_once` succeeds
- **THEN** the CLI reports that the decision was delivered; it does not claim the tool call ran

#### Scenario: An unknown request id

- **WHEN** the request id is not pending
- **THEN** the CLI prints the server's 404 message and exits 1

### Requirement: Task-center verbs

`sebas shell tasks` SHALL expose the task center's list, show, create, claim, release, assign, review, close, comment and refresh operations against a project. A claim conflict SHALL exit 1 with the holder the server names, and a disabled task center or a missing task tracker SHALL be reported with the server's own message.

#### Scenario: A lost claim race names the holder

- **WHEN** a claim is refused because another actor holds the task
- **THEN** the CLI prints the holder named by the server and exits 1

#### Scenario: A missing task tracker is reported as the server reports it

- **WHEN** the task tracker CLI is not installed
- **THEN** the CLI prints the server's message and exits 1; it does not present an empty task list

### Requirement: Operations views are read-only

The archive, usage, provider, agent and skill verbs SHALL only read: `archive list`, `archive show`, `usage`, `providers list`, `providers defaults`, `providers probe`, `agents list`, `skills list`, `skills show`. No verb in the group SHALL create, update or delete a provider, an agent, a skill, or a user. The preset table is retired with the single-`base_url` provider contract, so `providers presets` SHALL NOT be a verb.

#### Scenario: Provider secrets are never printed

- **WHEN** `providers list` runs
- **THEN** the output carries the provider rows as the server reports them, without any secret value

#### Scenario: A provider probe stores nothing

- **WHEN** `providers probe <name>` runs
- **THEN** the probe result is printed and no provider row changes

### Requirement: Accepted is not reported as effective

A verb that asks the workbench to change a session's model or permission mode SHALL report that the request was accepted; it SHALL NOT claim the execution body applied the change, because a generic ACP agent may refuse it.

#### Scenario: Switching mode on an agent that cannot

- **WHEN** `sessions mode <session> allow` is accepted by the server but the agent does not support mode switching
- **THEN** the CLI reports the request as accepted and does not print the new mode as effective

### Requirement: Server rejections are reported verbatim

When the workbench rejects a request, the CLI SHALL print the server's status and message and SHALL NOT translate, summarize or replace it. A rejection SHALL NOT be presented as an empty result.

#### Scenario: A typed rejection keeps its wording

- **WHEN** the server answers 400 with its own message
- **THEN** stderr carries that message and the process exits 1
