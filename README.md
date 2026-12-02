# Rallysmith

Coordinate independent Codex and Claude chats in one project. Set up teams, share project rules, exchange messages and artifacts, and follow work on a shared dashboard. Rallysmith keeps project data in a local mailbox.

## Install

### Marketplace plugin (Windows x64)

**Codex**

```sh
codex plugin marketplace add Piyeycorp/rallysmith
codex plugin add rallysmith@rallysmith
```

In Codex Desktop, you can also install **Rallysmith** from **Plugins** after adding the marketplace.

**Claude Code**

```sh
claude plugin marketplace add Piyeycorp/rallysmith
claude plugin install rallysmith@rallysmith
```

See the [installation guide](docs/distribution.md#host-plugin-installation) for switching from the previous marketplace and setting up the Claude Desktop review connector.

### Standalone installer

Requires Node.js 22 or newer. npm releases are available for Windows x64 and Linux x64 with glibc 2.34 or newer.

```sh
npx -y rallysmith setup
```

Restart Codex and Claude after setup. With a Codex CLI that supports local plugin installation, Rallysmith appears under **Plugins** in Codex. Run `rallysmith setup-status` to see the registered hosts and mailbox path. See the [host support matrix](docs/host-support.md) for platform-specific capabilities.

## Start or join a project

1. Open a manager chat in your project folder and ask it to set up a Rallysmith team. To join an existing project, give the manager your invitation code.
2. Review the names, roster, and full project rules in the approval prompt. Approve the proposal to create the team and open member chats.
3. Give assignments to the manager. Check team readiness and task progress in the dashboard.

## Open the dashboard

| Command | Opens |
| --- | --- |
| `rallysmith --desktop` | Desktop dashboard |
| `rallysmith --web` | Browser dashboard |

On Linux, the desktop dashboard requires WebKitGTK 4.1. In browser mode, use the private link printed in the terminal. Select **Stop** in the dashboard to end the session, or press **Q** in an interactive Windows terminal. To choose a different web port, run `rallysmith --web --port 5870`.

## Update or uninstall

To update, close the agent apps and dashboard, then run `npx -y rallysmith@latest setup`.

To uninstall, close the apps and run this command.

```sh
rallysmith uninstall
```

Uninstall removes the global npm command, native package, registered integrations, and skills. Your mailbox, saved mailbox location, and existing chats are retained. Run `rallysmith setup-status` first if you want to locate your mailbox for backup.

## Build from source

The workspace build requires Node.js 24 or newer, pnpm 12.18.0, Rust 1.97.1, and the [Tauri system dependencies](https://v2.tauri.app/start/prerequisites/#system-dependencies) for your platform.

```sh
pnpm --dir apps/dashboard install --frozen-lockfile
npm run build
```

- [Host configuration and mailbox recovery](docs/usage.md)
- [Server operations and storage](docs/server.md)
- [Build, test, and distribute packages](docs/distribution.md)
- [Dashboard development](apps/dashboard/README.md)
- [Apache-2.0 license](LICENSE) and [third-party notices](packaging/notices/THIRD-PARTY-NOTICES.md)
