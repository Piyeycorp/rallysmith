# Test record schemas

These JSON Schemas independently check records produced by the integration tests. They are test inputs, not runtime configuration, application dependencies or skill resources. Runtime validation and authorization are implemented in Rust.

| File | Records checked |
|---|---|
| `messages.schema.json` | Messages, artifacts, acknowledgments, observations and project overlays |
| `rules.schema.json` | Rules publication, fetch evidence, adoption and readiness |
| `cli-setup.schema.json` | CLI setup receipts |
| `desktop-setup.schema.json` | Desktop setup receipts |
| `chat-state.schema.json` | Independent chat observations and relationships |
| `onboarding.schema.json` | Onboarding status and assignment observations |
| `runtime.schema.json` | Tasks, team snapshots, workspace snapshots and owner actions |

Use JSON Schema 2020-12 with format checking. Record version fields describe the emitted shapes; they do not establish authority, liveness or successful execution. Tests must check those relationships and behavior separately. Examples under `tests/fixtures` are synthetic and cannot authenticate a real operation.
