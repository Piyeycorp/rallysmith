# Rallysmith

Coordinate independent Codex and Claude chats with shared project rules, tasks, messages, and artifacts. Rallysmith stores project data in a local mailbox.

## Install

Requires Node.js 22 or newer and Windows x64 or Linux x64 with glibc 2.34 or newer.

```sh
npx -y rallysmith setup
```

In an interactive terminal, choose hosts and review the changes before selecting **Install**. Claude Code CLI configures direct project tools and skills. Claude Desktop on Windows and macOS configures both the shared Code project tools and the local review connector. Explicit setup flags and unattended runs use native setup directly. The [Claude Code marketplace](docs/distribution.md#host-plugin-installation) remains a separate install route.

To update a direct installation, choose **Keep existing registrations**. The wizard selects it when native setup verifies a saved receipt. It keeps the saved host list and skill scope, including a Desktop review-only registration. Without a verified receipt, choose hosts explicitly.

Restart your selected hosts after setup. With a Codex CLI that supports local plugin installation, Rallysmith appears under **Plugins** in Codex. Run `rallysmith setup-status` to see the registered hosts and mailbox path.

## Start a team

1. Open a manager chat in your project folder. Ask it to create a Rallysmith project and team, or give it an invitation to join an existing project.
2. Review the project, roster, and rules in the approval prompt. Approve to create the team and open its member chats.
3. Give work to the manager. Use the dashboard to follow tasks and check team readiness.

## Open the dashboard

| Command | Opens |
| --- | --- |
| `rallysmith --desktop` | Desktop dashboard |
| `rallysmith --web` | Browser dashboard |

The Linux desktop dashboard requires WebKitGTK 4.1. In browser mode, use the link printed by Rallysmith. Press **Q** in the terminal or select **Stop** in the dashboard to end the session.

## Update

Close the agent apps and dashboard, then run `npx -y rallysmith@latest setup`. Setup keeps your existing mailbox location.

Setup stages the running launcher and the matching native package before installing them from local archives. When a native executable needs repair, setup checks the replacement package against the running installation before updating the global npm prefix. If verification fails, run setup from a trusted copy of the requested release.

## Uninstall

Close the agent apps and dashboard, then run this command.

```sh
rallysmith uninstall
```

Uninstall removes the global npm command, native package, registered integrations, and skills. It keeps your mailbox, saved mailbox location, and existing chats. Use `rallysmith setup-status` before uninstalling to find your mailbox for backup.
