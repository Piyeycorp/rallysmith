# Manager presets

Role labels are free text: Business Analyst and other owner-selected roles are supported, including spaces, Unicode and punctuation. Labels must be nonblank, at most 128 characters and contain no control or directional formatting characters. Presets and the role table are suggestions, not an allowlist. Manager authority comes from the recorded manager participant ID, never a role label; an ordinary member labelled manager remains an ordinary member. The CLI accepts comma-separated labels or a JSON array when a label itself contains a comma.

The three named presets in [team-presets.json](team-presets.json) share the [start-team skill](../../../../../packages/skills/start-team/SKILL.md) and the compiled guided setup command. They select recommendations, not identities or permissions. The owner may edit role selection, providers, names and the [recommended rules](recommended-rules.md). Roles remain defined separately in [roles/README.md](../roles/README.md).

```text
rallysmith team-presets
rallysmith start-team-local "PROJECT NAME" software-team
rallysmith start-team-local "PROJECT NAME" small-team
rallysmith start-team-local "PROJECT NAME" review-team
```

These are working local CLI entrypoints after building the executable, not installed provider slash commands. Preset/rules data is embedded at compile time; changing it requires a rebuild. No dependency, service or plugin is installed by setup. Current support is Windows under the trusted local account. Install the host package for account-wide skill discovery.

Setup handles a **fresh project** with one manager and one or more selected members. The owner confirms the exact roster, project-scoped peer permissions and rules before any mailbox write. Existing projects and partial setup directories are never overwritten. The resulting record identifies requested independent chats and rules stored in the mailer; it does not create or name live chats, bind the manager's current host, record member adoption or mark a team ready. Query chat observations and onboarding readiness separately. See [usage and limits](../../../../../docs/server.md#local-owner-commands).
