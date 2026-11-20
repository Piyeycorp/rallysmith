# Rallysmith server

The Rust executable provides a stdio MCP server, local account storage, project/team setup, scoped messages and artifacts, canonical project rules, chat bindings and a loopback owner dashboard. It supports authorized project content. Native Windows/macOS/Linux qualification is tracked in the [support matrix](host-support.md).

## Startup and data

Use `rallysmith codex` or `rallysmith claude-code` in the selected project workspace. Use `rallysmith claude-review` for the separate Desktop card. These connections use one account-local `rallysmith.sqlite` for every project. Fresh Windows setup creates `%LOCALAPPDATA%\Rallysmith\data\mailbox` with an account-private parent for Claude Desktop. Setup preserves existing mailbox locations. Native setup saves its selected directory for ordinary CLI, UI and MCP startup, including after integration removal. Without a saved selection, standalone commands use `%LOCALAPPDATA%\Rallysmith` on Windows, `~/Library/Application Support/Rallysmith` on macOS, and `${XDG_DATA_HOME:-~/.local/share}/Rallysmith` on Linux. An explicit `RALLYSMITH_DATA_DIR` overrides the complete root. The provider selects the appropriate host identity and review path. See [host configuration](usage.md).

Participant credentials are generated locally in `mailboxes/PROJECT/credentials/PARTICIPANT.token` below that private root. Windows uses private ACL, owner and reparse-point checks. POSIX storage requires current-user ownership, directories no broader than 0700, regular files no broader than 0600, and trusted non-writable ancestors. Symlinks, shared roots and permission drift fail closed without silently repairing existing data. macOS extended ACL allow entries are also rejected. New private files receive restrictive creation modes before content is written. Same-user malicious process isolation is outside the trust model.

`RALLYSMITH_MCP_LOG=1` enables optional diagnostics at `mcp-diagnostics.jsonl` below the selected private root. It is disabled by default and records transport/tool metadata rather than arguments, bodies, credentials or review proofs. For a Claude review creation failure, the tool also returns the failing step and available OS or SQLite error codes so that a storage failure can be diagnosed even when the log cannot open. Logs and the live data directory must not be committed or shipped.

Each logged connection has a random UUID, process ID and startup executable SHA-256/version. Request/response pairs retain numeric RPC IDs (string IDs are hashed), tool names, allowlisted result codes/states and a hash of valid message/dedupe UUIDs for send reconciliation. Similar payloads with different IDs remain separate operations. No body, preview, project/participant IDs, raw operation UUIDs, credentials or paths are recorded. EOF and transport-error events distinguish observed stream closure from an application result; they do not establish why a host closed the stream or prove a process crash. Missing events alone are inconclusive, particularly if logging was disabled, the connection used another root, or the process was killed.

## Setup, identity and rules

Managers use `create_manager_project`, `issue_manager_invitation` and `join_manager_project` through their host connection. Setup and rules changes require owner review of the exact proposal. Invitations are one-time and add a separate team to the existing project. They grant manager messaging, not cross-team artifacts or member inboxes.

Rallysmith generates UUIDs independently of names. `get_my_identity` recovers the current chat's saved participant, project/team names and IDs, manager contact and project-owner flag. Custom roles are nonblank safe labels up to 128 Unicode characters. Presets are suggestions; the recorded manager participant ID determines manager authority.

Project/team/participant names allow safe Unicode, punctuation and emoji up to 256 characters. Team names and participant names must be unique within the project after trimming and Unicode lowercase comparison; stored display text retains the approved spelling. Control and directional formatting characters are rejected. Host chat references, cryptographic proofs and digests retain their own formats and do not grant authority by themselves.

Rules are project-wide. Only the founding manager proposes `update_project_rules` for owner approval. Each participant fetches `get_team_rules` and adopts its exact current revision/digest using its own `ack_team_rules` proof. Membership, credential or binding changes invalidate affected adoption. `get_team_status` reports recorded readiness, not current chat liveness. No member can adopt for another participant.

Rules are nonblank and at most 16 KiB of UTF-8. Full-content fetch evidence is scoped to the authenticated participant, current binding/credential, rules revision and MCP connection, and expires after ten minutes. A restarted connection fetches for itself. Publishing rechecks the exact approved content, predecessor, founding-manager authority and roster; a changed proposal or stale revision requires fresh review. Peer messages and rule text cannot establish publishing authority or override higher-priority host instructions.

Setup receipts describe approved setup-time observations, not current readiness. Desktop launch reservations retain the native host-returned child ID, creator and workspace. The child onboards through its own host connection against that reservation. Missing launch evidence stays pending; uncertain launches are reconciled rather than replaced. Readiness requires the current required roster's saved bindings and own-connection rule adoption; it does not prove chat liveness or future compliance.

## Messages and artifacts

Use `generate_ids` for new message/artifact/request IDs, and retain IDs on unchanged retries. `send_message` requires the authenticated sender, recipient and current send grant. Its `data_class` defaults to `project`; `synthetic` is also valid for isolated tests; omit `destination` or use `pilot-mailbox`.

`send_message` mutates an account-local SQLite mailbox, not a network destination selected by its caller. Participant UUIDs select recipients under project/peer grants; they are not URLs. This says nothing about whether the host or model processes content remotely. Tool annotations describe these semantics and do not grant trust or bypass host review. The flat MCP input schema describes field types and enum/length limits; Rust validates cross-field envelope requirements and authority before storage.

Distinguish these outcomes:

- **Host denial:** Auto-review can reject before dispatch. Report the exact observed denial and stop; Rallysmith cannot approve it or know a host approval is pending. Do not retry, relay or repackage the denied content.
- **Server rejection:** `unauthorized` means Rallysmith received a call but could not authorize its routing, binding, identity or grants. It is not an owner-approval request. Recover only the current chat's own identity and inspect the intended scope.
- **Unknown:** a missing/failed response does not establish whether a commit happened. Preserve operation IDs and reconcile with `get_send_status` and `check_send_payload`. Not-found cannot exclude an in-flight commit; recovery or retry remains a separate authorized mutation.
- **Stored/existing:** the message is committed (or the identical request was already committed). Receipt and acknowledgment remain separate recipient actions, and neither establishes execution or task completion.

Only offer host approval controls verified for the actual host/version. OpenAI documents `/approve` for its open-source TUI; that does not establish support in Codex Desktop or an MCP API Rallysmith can invoke. See [Auto-review](https://learn.chatgpt.com/docs/sandboxing/auto-review).

Optional envelope metadata consists of `kind` and `preview` together, plus a UUID `correlation_id` and a nonempty body. Kinds are `delegation`, `handoff`, `review` and `coordination`; preview is at most 256 Unicode characters. Invalid metadata returns `invalid_request` with the relevant field and correction. A `reply_to_message_id` must reference an authorized incoming message.

`get_send_status` and `check_send_payload` inspect uncertain outcomes before a retry; `recover_send` resumes an authorized durable intent and `cancel_pending_send` cancels a still-pending intent. A stored result does not mean delivery. Recipients separately use `list_unread`, `read_message`, `mark_received` and `ack_message` under their grants. Acknowledgment is not task completion.

Deduplication is scoped by the authenticated sender, project and operation. Identical authorized retries preserve the original result; changed content under the same IDs conflicts. Unknown outcomes remain unknown until checked. Message state cannot establish review, acceptance or execution. Referencing an artifact never grants access, and a changed candidate invalidates affected review and testing.

`put_artifact` stores bounded bytes with producer, recipient, candidate and SHA-256. `get_artifact` requires the intended recipient and current grants. Artifact copies for different authorized recipients are separate records. Referencing an artifact does not grant access; candidate/digest and independent review/test reports must refer to the same work.

## Board and dashboard

`record_team_task`, `update_team_task` and `get_runtime_view` are available to registered teams automatically. Managers manage team work; members update assigned tasks. Current binding, membership, rule adoption, expected revision and evidence checks remain enforced. Done requires a matching authorized artifact and remains `reported_not_independently_verified`.

For an owner-approved exception, a bound team manager can finish a task assigned to them after independent review and applicable QA. Put the exact candidate In review, then supply `completion_artifact: { "artifact_id": "<fresh UUID>", "content_hex": "<evidence bytes in hex>" }` on the Done update with the same candidate and current revision. In `evidence`, reference any authorized independent reports separately. Rallysmith commits the private artifact and Done report together. The artifact is scoped to the project, team and task and appears as a reference on that task. Standard mailbox sends and artifact retrieval still use peer grants. Rallysmith records the manager's report and digest. The underlying approval, review and QA results remain separate evidence.

Tasks use Backlog, Todo, In progress, In review, Done and Deferred. Creation starts in Backlog or Todo. In review requires a named candidate; Deferred requires a blocker. Blocked is a separate grouping and can accompany active work. Task updates compare the expected revision and recheck current evidence access, including on retries. Message storage, receipt, acknowledgment and review-message presence never advance a task automatically.

`rallysmith --web` opens the owner dashboard in a browser at port 5869 by default. `--port PORT` overrides it and `--no-open` suppresses browser launch. The printed access link establishes a private browser cookie named for the port, so simultaneous dashboards can share a browser profile. In desktop mode (`--desktop` or `--ui`), the server binds a separate loopback port and passes the private link directly to the Rallysmith window. If the window fails to confirm startup within 30 seconds, Rallysmith closes the listener and stops the desktop process. Both modes require CSRF, Host and Origin checks for writes. The server bounds request lifetimes and concurrent connections. Interactive Windows terminals show a dashboard status screen with **Q** to quit, including while the desktop window is starting. When the session ends, Rallysmith restores the previous screen. Desktop launches without an interactive console print plain status lines. **Stop** ends either session. Closing the desktop window also ends its session, while closing a browser tab leaves its session running.

HTTP headers and request bodies share a two-second read deadline; response writes have a separate two-second budget. Headers are limited to 16 KiB, bodies to 64 KiB, and at most 16 connections are handled concurrently. A stalled connection expires without stopping the UI process. Responses are not cached, refuse framing and use a nonce Content Security Policy. The local access link and cookie protect against other websites and users, not malicious processes under the same trusted operating-system account.

The owner sees metadata for every stored project message, including historical and cross-team routes. Agent MCP views retain their own grants. Bodies, credentials and artifact bytes are excluded from snapshots. `export-workspace-local` writes a private disconnected owner snapshot; `export-team-view-local PROJECT TEAM` writes a scoped team snapshot. Regenerate exports to refresh them.

The live owner's Activity view retrieves stored history through cookie-authenticated `/api/activity` pages. Project/team, member, event group and text filters apply before selecting each page. Session-signed cursors bind the page boundary to its scope and filters, with a stable event key for equal timestamps. Each request returns at most 100 metadata entries (the UI requests 50); this page size is not a total-history cutoff. Newer inserts do not shift an older page boundary. This read-only route does not widen agent MCP access, change snapshot bounds, migrate the database or fetch message bodies/artifact bytes.

## Local owner commands

Administrative commands run under the trusted local account; peer content cannot authorize them:

When run in a terminal, local commands print a readable result. Append `--json` to setup, status, uninstall or a local report command for machine-readable output. Piped results keep their existing JSON format. Set `NO_COLOR` for plain terminal output.

- `setup`, `setup-status` and `uninstall` manage direct host MCP/skills integration. Setup preserves unrelated TOML/JSON settings and records private ownership and backups. Native uninstall removes only unchanged owned integrations. The global npm launcher then removes its command and platform package. The mailbox and its saved location are retained. See [distribution](distribution.md).
- `team-presets` lists roster suggestions. `start-team-local PROJECT_NAME PRESET` guides fresh CLI setup; `get-team-setup-local PROJECT TEAM` reads its saved receipt. CLI role lists accept comma-separated values or a JSON array for labels containing commas.
- `create-team-chats-local PROJECT TEAM WORKSPACE`, `get-team-chats-local PROJECT TEAM` and `reconcile-team-chat-local PROJECT TEAM PARTICIPANT` manage explicitly selected independent CLI chats. Uncertain launches are retained and never blindly recreated. Desktop setup uses the host's native chat creation tools instead.
- `onboard-team-local PROJECT TEAM` coordinates saved CLI rule adoption; `--allow-claude-rules` is an explicit operator choice for the narrow Claude continuation. Host denials still apply.
- `backup-local PROJECT NAME` and `restore-local PROJECT NAME BASE PARTICIPANTS...` support project-scoped recovery. See the [recovery guide](usage.md#backup-and-restore).
- Rotation, revocation and configuration commands remain operator workflows. The [local-account tests](../tests/integration/test_local_account.py) and [rule tests](../tests/integration/test_team_rules.py) show their validation boundaries.

Build and test commands are in the [product README](../README.md). Test-only record schemas and fixtures live under `tests/integration/schemas` and `tests/integration/fixtures`; the executable enforces authority and cross-field relationships directly in Rust. Private credentials, data, logs and recovery snapshots are never package contents.
