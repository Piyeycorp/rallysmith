# Responsibilities

Role labels are free text: Business Analyst and other owner-selected roles are supported, including spaces, Unicode and punctuation. Labels must be nonblank, at most 128 characters and contain no control or directional formatting characters. Presets and the role table are suggestions, not an allowlist. Manager authority comes from the recorded manager participant ID, never a role label; an ordinary member labelled manager remains an ordinary member. The CLI accepts comma-separated labels or a JSON array when a label itself contains a comma.

Roles describe responsibilities, not identities, authorization or skills. A project selects only those needed and maps them to durable participants in its overlay. Independence requires a distinct participant and context when the relevant gate requires it.

| Role | Responsibility |
|---|---|
| Manager | Priorities, assignment coordination, conflicts, dependencies and escalation; maintain truthful state. |
| Architect | Architecture, contracts and technical tradeoffs appropriate to the work. |
| Designer | User experience and design evidence when applicable. |
| Developer | Implement within the assigned scope and submit the exact candidate with evidence and limits. |
| Independent code reviewer | Assess a stable candidate and report findings without approving their own work. |
| Tester | Run applicable acceptance checks and report actual results and limitations; remain independent when required. |
