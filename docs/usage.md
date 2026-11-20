# Use Rallysmith

Rallysmith runs under the current operating-system account. Keep its executable/package at its installed location and its database outside the application bundle. Project content is supported within the approved project and peer permissions.

## Open the dashboard

Run `rallysmith --desktop` or `rallysmith --ui` to open a desktop window. Close the window or use its Stop button to end that dashboard session.

Run `rallysmith --web` to open the same dashboard in your browser. It listens on `127.0.0.1:5869` by default. Use `--port PORT` for another nonzero port and `--no-open` to print the private access link without opening a browser. An occupied port produces an error.

Press Q or q in the interactive Windows terminal, without Enter, to stop and restore the prior screen. Browser Stop supports redirected/noninteractive launches. The server has no automatic idle shutdown; closing the browser tab leaves it running. `NO_COLOR` disables colors. Forced process termination cannot run terminal cleanup.

The dashboard provides project/team filters, board tasks, readiness, messages and activity. Every registered team has its board automatically. The owner message history includes all project routes, with agent MCP access scoped separately. In the live dashboard, choose **View message** to load the stored body as plain text without recording receipt or acknowledgment. Message search and pagination use metadata. Workspace snapshots contain metadata only.

Choose **Archive** on a project card in **All projects**, or use **Archive project** or **Archive team** in the board header. Select **Archived** at the bottom of the sidebar to open the read-only list of archived projects and teams. Use **Restore** there to return an item to the active list. Restoring a project keeps any separately archived teams in the archive. Archiving preserves tasks, messages, artifacts, and chat bindings. Agent access continues while archived.

Right-click a project in the sidebar or on its card for **New task** and **Archive project**. New task opens the form for that project. Use the chevron beside a sidebar project to show or hide its teams.

On the **Team** tab, choose **Remove member** to end that participant’s Rallysmith access and take them off the active roster. Their messages, artifacts, task history, and Codex or Claude chat are kept. The current team manager and the founding manager are protected from removal.

## Account-wide host connection

The [host plugins](distribution.md#host-plugin-installation) bundle MCP configuration and skills. Use [`npx -y rallysmith setup`](distribution.md#account-setup) for account-wide installation. Setup registers the native executable by absolute path and uses a local Codex plugin when supported. Use one route per host. Replace the example path below with the path to the installed native executable when configuring a host manually.

```json
{
  "mcpServers": {
    "rallysmith": {
      "command": "/absolute/path/to/rallysmith",
      "args": ["claude-code"]
    }
  }
}
```

For Codex, use its TOML MCP configuration and the argument `codex`:

```toml
[mcp_servers.rallysmith]
command = "/absolute/path/to/rallysmith"
args = ["codex"]
```

No token belongs in this configuration. Both providers use one database in the [platform data root](server.md#startup-and-data). Native setup saves a deliberate `--data-dir` selection for ordinary CLI, MCP and UI startup as well as setting it on direct registrations. A manual environment override must be consistent across both hosts and the UI.

### Claude review connector

**Rallysmith** (`rallysmith`) runs `claude-code` for project tools. **Rallysmith Review** runs `claude-review` for the embedded card. Project operations require an authenticated Code session. The originating Code chat alone consumes its exact approved proposal.

With the Windows x64 Code marketplace plugin, install the matching **Rallysmith Review** MCPB explicitly through Claude Desktop's Extensions settings. The direct setup option is `rallysmith setup --hosts claude-desktop`. If you configure both hosts through direct setup, select `--hosts claude-code,claude-desktop`. Use one review connector and restart Claude Desktop after updating. See [installation and removal](distribution.md#host-plugin-installation).

The MCPB uses the same native data-root resolution as the Code plugin and direct server. Under the same local account, both use the saved data root or the native default. If you deliberately set `RALLYSMITH_DATA_DIR`, both host-launched processes must receive the same absolute path. For a connector-specific override, use the existing direct registration and match the Code process's resolved root. Switching review connectors leaves existing data in place.

Use one connected local Rallysmith Review connector. When Claude hides the link between that connector's installed ID and its review tool, the native servers can verify the connection using a proof tied to the pending review and the originating Code chat. The same review connection must present the proof when opening the card. Ambiguous connectors and failed verification leave the review pending.

### Switching review connectors

1. Run `rallysmith setup-status --json` with the original `--home` and `--codex-home` options, if used. Record the registered hosts, project scope, and saved `dataDir`. Check that it is the mailbox you intend to keep and that both Claude processes will use it, including any explicit `RALLYSMITH_DATA_DIR`.
2. To move from direct setup to the MCPB, close the affected hosts and run `rallysmith uninstall` with the same location options. Uninstall removes the entire owned registration in that receipt, including other registered hosts. The global npm uninstall also removes the launcher. The saved mailbox selection and data are retained.
3. Recheck `setup-status --json` using the same location options before re-registering any host. If npm removed the launcher, use `npx -y rallysmith@VERSION setup-status --json`. Confirm the saved `dataDir` matches the path recorded before uninstall. If it differs, stop and resolve the selection before running setup.
4. Run setup again for the remaining direct hosts only. Reuse the location and project options, and use the same absolute `--data-dir` if selecting it explicitly. If npm removed the launcher, use `npx -y rallysmith@VERSION setup` with those options and the remaining `--hosts` list. Verify the final hosts and mailbox. Skip re-registration when no direct hosts remain. Then install the MCPB in Claude Desktop.
5. To return to direct setup, remove the MCPB from Claude Desktop Extensions, then configure the direct review registration using the same mailbox. If a direct receipt already covers other hosts, uninstall that receipt, verify the saved mailbox, and run setup for the complete intended host list. Verify the final hosts and saved mailbox with `setup-status`.

The card displays the exact setup or rule proposal. Use its approval controls; ordinary chat text does not substitute for a recorded decision. If a tool returns `review_pending`, open its review through the indicated connector, then continue the originating operation with the unchanged proposal. Changed proposals require fresh review. An unavailable card leaves the review pending; report unavailable controls rather than using another approval route.

During project creation or invitation joins in a Claude Desktop local Code chat, use **Approve proposal** or **Request changes** on the Rallysmith card. The manager chat waits up to two minutes and resumes when the card records your decision. If the wait ends first, use the card and continue in the same manager chat. Other Claude reviews use a separate native **Continue** question. Rallysmith checks the saved decision before applying the proposal.

## Create or join a team

Ask a manager chat to create a project and team, or to join using an invitation. Names may contain safe Unicode, punctuation and emoji; project/team/participant IDs are generated UUIDs. Team names and participant names must be distinct within their project. Custom role labels are supported up to 128 Unicode characters; they do not confer manager authority.

Review project/team names, the manager/member roster, full rules and creation/chat scope before approving. Setup opens new independent member chats using the selected host. Managers record the host-returned launch references and coordinate each member's onboarding and rule adoption. Retain unknown/failed launch attempts for reconciliation rather than creating duplicates.

The founding manager issues a one-time invitation for another manager with a separate team. The invitation binds the join to the existing project and current rules. It grants manager messaging, not cross-team artifact access or ordinary member inboxes.

## Rules and readiness

Rules are project-wide. `get_my_identity` identifies the founding manager using `is_project_owner`. That manager proposes `update_project_rules` for owner review. Each participant fetches and acknowledges the exact current revision/digest for its own binding; a manager cannot acknowledge for members.

Newly approved setups allow authorized project content. Existing projects keep their saved rules; installation does not silently rewrite them. Managers coordinate their members and report recorded readiness. Readiness does not establish that a chat is running or will automatically process stored mail. Use an explicit follow-up in an existing manager chat when needed.

## Messages, artifacts and tasks

Message `data_class` defaults to `project`; use `synthetic` for isolated test content. The local destination can be omitted. Generate UUIDs for new records and retain them on unchanged retries. Check uncertain send outcomes before repeating them. Recipients separately record receipt and acknowledgment; neither is execution or task completion.

For optional message envelopes, supply `kind` and `preview` together with a UUID `correlation_id` and nonempty body. Kinds are `delegation`, `handoff`, `review` and `coordination`; preview is at most 256 Unicode characters. Validation errors identify the field to correct.

Check current peer grants before choosing an artifact recipient. Use Rallysmith artifact storage/retrieval and verify exact bytes, candidate and digest. A reference does not grant access. Keep independently authored review/test reports tied to the same candidate.

Create actual board tasks and report their state transitions explicitly. Done requires matching authorized evidence and remains a report rather than independent platform verification. Owner edits are labelled and revision-checked. Drag empty board space to scroll; drag a card to move it, or open its editor for keyboard operation.

## Backup and restore

```powershell
rallysmith backup-local PROJECT SNAPSHOT
rallysmith restore-local PROJECT SNAPSHOT 'C:\path\to\recovery-base' PARTICIPANT_UUID_1 PARTICIPANT_UUID_2
```

Backups are private project-scoped snapshots below `backups/` in the selected platform data root. A failed operation may retain private staging for inspection. Restore reads the named snapshot from the current data root and writes to the explicit recovery base. It can add an absent project to a database containing other projects without replacing them. An identical retry is bound to the same snapshot and selected roster.

Restore creates fresh credentials for selected participants, revokes unselected participants and old publication approvals, cancels pending sends and requires rule readoption. Snapshot-era authority may be older than later revocations: the operator must reconcile the selected roster with current decisions. Do not point restore at live data or attempt legacy-schema conversion without a separately qualified procedure.

## CLI workflows and removal

`team-presets` lists CLI roster suggestions. `start-team-local "PROJECT NAME" PRESET` guides fresh CLI setup without creating chats. `get-team-setup-local PROJECT TEAM` reads the saved receipt. CLI role lists accept comma-separated values or a JSON array for labels containing commas.

`create-team-chats-local PROJECT TEAM WORKSPACE` separately reviews and creates independent CLI chats. Use `get-team-chats-local PROJECT TEAM` to inspect attempts and `reconcile-team-chat-local PROJECT TEAM PARTICIPANT` to check uncertain launches without recreating them. `onboard-team-local PROJECT TEAM` coordinates saved-chat rules adoption. Its `--allow-claude-rules` option requires explicit operator authorization for the narrow Claude continuation; denials remain effective. The optional CLI wake workflow is operator-confirmed and does not support Desktop bindings.

Use native `setup-status` to inspect direct integrations and `uninstall` to remove unchanged owned registrations/skills and restore replaced entries. Retain the same `--home`/`--codex-home` location options used for setup. Native uninstall preserves the selected data root and does not remove npm binaries. npm manages package updates/removal; the host plugin manager manages plugins. Close affected invocations before replacing native files, especially on Windows. Mailboxes, exports and host-owned chats have a separate lifecycle.
