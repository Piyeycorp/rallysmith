# Server

This Rust application builds the `rallysmith` executable: the MCP server, account-local database, owner dashboard server, setup and recovery commands.

Run Cargo from this directory so `.cargo/config.toml` applies. From the repository root, `npm run build` builds the dashboard and both executables. `npm run test:native` and `npm run check:native` select the server.

Native defaults live in `resources/defaults/`. Dashboard, skills and branding arrive through the generated `dist/native-resources/` bundle, copied by `build.rs` into Cargo's output directory. The executable embeds its resources and does not read the source checkout at runtime.

See the [server guide](../../docs/server.md), [repository build instructions](../../README.md#build-and-test) and [distribution guide](../../docs/distribution.md).
