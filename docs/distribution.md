# Build and distribution

Rallysmith has one public npm command, `rallysmith`, and host plugins containing its MCP configuration and five shared skills. The Node launcher selects the matching native package for the current OS/CPU and passes arguments, streams and exit status through. The explicit `setup` command uses npm to install the selected version globally when needed. Node 22 or newer is required.

Install from npm with `npx -y rallysmith setup`. Public native packages are available for Windows x64 and Linux x64. Check the [support matrix](host-support.md) before advertising another target. The marketplace commands below require a published distribution catalog.

## Host plugin installation

For Codex, add the marketplace and install Rallysmith from the CLI or from **Plugins** in Codex Desktop:

```sh
codex plugin marketplace add Piyeycorp/rallysmith
codex plugin add rallysmith@rallysmith
```

For Claude Code, use its plugin commands:

```sh
claude plugin marketplace add Piyeycorp/rallysmith
claude plugin install rallysmith@rallysmith
```

The repository serves the Codex catalog at `.agents/plugins/marketplace.json` and the Claude Code catalog at `.claude-plugin/marketplace.json`. Both pin the published `@piyeycorp/rallysmith-marketplace-win32-x64` package. Use account setup on other supported targets.

If you added Rallysmith from the previous marketplace repository, remove the `rallysmith` marketplace in your host's plugin manager, then re-add and install it with the commands above.

The marketplace package includes both host manifests, the five skills, and the server and dashboard executables. The host starts the bundled server directly from the installed plugin. Codex starts the server from the plugin directory, so Rallysmith verifies the current chat's checkout from the header of its local Codex session record before handling project tools. If that record is missing or ambiguous, Rallysmith reports `workspace_unverified`. Claude Code resolves its installed executable using `CLAUDE_PLUGIN_ROOT` and uses the host-supplied working directory for the checkout. See the official [Codex plugin guide](https://developers.openai.com/plugins/build/plugins) and [Claude marketplace reference](https://code.claude.com/docs/en/plugins/marketplace-reference).

The build copies the existing Rallysmith logo from `assets/brand/` into the plugin's `assets/` directory. Codex references it through `interface.logo` and `composerIcon`; Claude's manifest provides the documented `icon` listing field. Each skill keeps its own SVG and `agents/openai.yaml` presentation metadata, included in both plugin packages and native standalone setup. Normal MCP startup also advertises the bundled logo through `serverInfo.icons`, using a data URI with no image download. Rendering is host-dependent: Claude Code ignores the listing icon at load time, and Claude's skill reference does not document per-skill custom icons. Bundling an asset or advertising an MCP icon does not guarantee those Claude screens display it. See the [Claude manifest reference](https://code.claude.com/docs/en/plugins-reference#directory-listing-fields).

Claude Desktop's owner-review connection is separate from the Claude Code plugin. On Windows x64, install the matching `rallysmith-review-VERSION-win32-x64.mcpb` in Claude Desktop under **Settings → Desktop app → Extensions → Manage → Advanced settings → Install Extension**. This is an explicit installation in the Desktop profile. The bundle uses the native server in `claude-review` mode. It requires no npm or Node.js installation.

The existing direct registration is also available. Install the command and select only that additional host when using the Code plugin:

```sh
npx -y rallysmith setup --hosts claude-desktop
```

This does not install Code skills or change the Code plugin. Top-level Desktop chats do not automatically import filesystem Code skills.

Code provides authenticated project tools. Use one **Rallysmith Review** connector for the embedded card. To switch an existing direct setup to the extension, [uninstall the complete direct registration and re-register the remaining hosts](usage.md#switching-review-connectors). Verify the saved mailbox path before enabling the new connector. When Claude hides the installed connector identity, the matching native servers verify the review route before opening the card. See the [Claude Desktop extension guide](https://support.claude.com/en/articles/10949351-getting-started-with-local-mcp-servers-on-claude-desktop).

## Account setup

To install Rallysmith from npm:

```sh
npx -y rallysmith setup
rallysmith setup-status
rallysmith --desktop
```

Setup installs the selected version in the global npm prefix and registers the native executable using its absolute path. Codex and Claude then start that executable directly. For a Node installation with an unwritable global prefix, use a user-writable npm prefix. If the host registration step reports a conflict after npm installs the package, resolve the conflict in the host and rerun setup.

Bare `rallysmith setup` in an interactive terminal opens the guided installer. Choose hosts with the arrow keys and Space, then press Enter to review. Select **Install** to start global npm preparation and native setup. Esc cancels before those changes. Setup commands with explicit flags, piped output, or CI keep their existing behavior.

Choose **Claude Code CLI** for direct project tools and skills. On Windows and macOS, **Claude Desktop** requests both Claude Code project tools and the local Desktop review connector in one native setup. That selection shares a Code registration with the CLI choice. Use the [Claude Code marketplace](#host-plugin-installation) independently if you prefer to install Code tools through Claude. For a marketplace install that needs only the direct review connector, use the explicit `setup --hosts claude-desktop` command above.

To update a direct installation, choose **Keep existing registrations**. The wizard selects it when `setup-status` verifies a saved receipt. Review shows that native setup will reuse the saved host list and skill scope, including a Desktop review-only registration. Without a verified receipt, choose hosts explicitly. Native setup still checks for competing routes.

Account-wide npm setup uses `codex plugin add` when supported by the Codex CLI on PATH. It installs the branded plugin from the local `rallysmith` catalog, with its skills and the installed native executable. An upgrade migrates Rallysmith's owned `rallysmith-npm` catalog or its direct Codex entry and skills. Setup uses direct Codex registration when plugin installation is unavailable or skills are scoped to a project.

Setup configures Claude Code by registering the native MCP executable and copying its skills. It can also register the separate Claude Desktop review connector on Windows/macOS. Use `--hosts codex,claude-code,claude-desktop` to select hosts explicitly. Setup refuses installations with competing Rallysmith plugin or MCP routes. Remove the competing integration through its host before running setup.

Setup runs in Rust, using the same native path and permission checks as the runtime. It uses `toml_edit` to preserve Codex comments/formatting and updates only the Rallysmith JSON entry. It records replaced content and owned skill hashes in a private registration receipt. Conflicts require explicit `--replace`; modified owned files, malformed configuration, unsafe paths and detected concurrent edits fail visibly. Failed setup rolls back staged integration writes.

Location options are absolute paths: `--home` creates an isolated account fixture, `--codex-home` selects Codex configuration, `--data-dir` selects the shared data root, and `--project` scopes copied skills to one checkout while MCP registration remains account-wide. Retain the home/Codex location options when inspecting or removing that setup. See [usage](usage.md).

Changing the selected hosts or project skill scope requires uninstall followed by setup. Direct Claude Code setup refuses an ambient `CLAUDE_CONFIG_DIR` override instead of guessing its configuration layout; isolated `--home` ignores ambient overrides. A private serialized receipt larger than 4 MiB is rejected before integration writes.

Fresh Windows setup creates an account-private mailbox directory at `%LOCALAPPDATA%\Rallysmith\data\mailbox`. Setup keeps an existing saved data directory or a mailbox already present at the original Windows location. The selected data root is saved separately from integration ownership. Normal MCP, CLI and UI processes recover it, including after integration removal. Existing data and host chats are never moved or removed. Older installation receipts are not silently adopted; select the existing data directory explicitly when switching installation routes.

## Local package build

Build the server and desktop shell with Rust 1.97.1 and their locked dependencies. The build checks both executables' versions and writes their paths and digests to a JSON manifest. Keep it with the local build outputs. [Tauri system requirements](https://v2.tauri.app/start/prerequisites/#system-dependencies)

```sh
npm run build:dashboard
node packaging/build-native.mjs > dist/native-build.json
node packaging/build-release.mjs --native-build dist/native-build.json --out /absolute/output
```

The native build remaps account, repository, Cargo cache, Rust toolchain and target-directory source paths to neutral prefixes. It preserves target-specific linker settings, including Windows static CRT, and scans UTF-8/UTF-16 binary content before accepting the executable. `--offline` uses already fetched locked dependencies. Clear ambient compiler flags and `RALLYSMITH_NATIVE_RESOURCES` before a release build. Both npm and native builds use the reviewed skill files listed in [the source allowlist](https://github.com/Piyeycorp/rallysmith/blob/main/packages/skills-files.txt).

The package builder stages a root package under `OUTPUT/root`, a native package under `OUTPUT/platforms/OS-CPU`, both npm tarballs directly under `OUTPUT`, and catalogs under `OUTPUT/distribution`. Its JSON result includes `rootDirectory`, `rootTarball`, `platformDirectory`, `platformTarball` and `distributionDirectory`. It checks both binaries against the same native build manifest, including version, OS/CPU and SHA-256 digests. The native package places the server and desktop executables beside each other under `bin/` and includes their SHA-256 metadata and notices. Linker-generated paths still require native checks on each target.

The Windows x64 build also stages `OUTPUT/marketplace-win32-x64`, with the verified executables under `runtime/`. Its result includes `marketplaceDirectory` and `marketplaceTarball`. It also emits `OUTPUT/rallysmith-review-VERSION-win32-x64.mcpb` from the same verified server bytes, with `claudeReviewBundle` and `claudeReviewSha256` in the result. The extension includes the logo, license and notices. Validate and smoke-test the marketplace tarball and the separate Desktop extension independently of standalone npm.

Host definitions are source templates under `packages/plugin/`, using neutral filenames. The source-root catalogs point to the published npm package. The plugin manifests and MCP configurations live in the staged packages. `prepare-npm.mjs` generates version-aligned `.codex-plugin/plugin.json`, `.codex-plugin/mcp.json`, `.claude-plugin/plugin.json` and `.claude-plugin/mcp.json` only inside the staged npm root. Templates and catalogs are excluded from the npm tarball. Always pack/publish the staged `OUTPUT/root` candidate or its generated tarball; running `npm pack` directly in the source checkout does not generate the plugin files.

You can prepare the standalone root package and preview the catalogs without a native executable. To validate the Claude marketplace plugin, build the Windows x64 marketplace package first:

```sh
node packaging/prepare-npm.mjs --out /absolute/output
claude plugin validate /absolute/output/marketplace-win32-x64/.claude-plugin/plugin.json --strict
claude plugin validate /absolute/output/distribution/.claude-plugin/marketplace.json --strict
```

Publish the qualified Windows x64 marketplace tarball before copying the matching `OUTPUT/distribution` catalogs to `.agents/plugins/marketplace.json` and `.claude-plugin/marketplace.json` on `main`. Direct npm setup uses the standalone launcher and native platform packages.

To test without a public registry, install both generated tarballs together in a disposable prefix:

```sh
npm install --global --prefix /absolute/test-prefix /absolute/output/piyeycorp-rallysmith-linux-x64-0.1.7.tgz /absolute/output/rallysmith-0.1.7.tgz --offline --ignore-scripts
```

Run the prefix's `rallysmith` command with `npm_config_prefix` set to that test prefix and `setup --home /absolute/disposable-home`. The automated [native package smoke](../packages/npm-launcher/test/native-smoke.mjs) verifies the one-command setup through a local registry, then launches the registered native executable with the registry offline and checks recovery and uninstall in an isolated account.

The root lists exact-version optional packages `@piyeycorp/rallysmith-{win32,darwin,linux}-{x64,arm64}`. Only qualified targets receive published binaries. Missing or mismatched packages fail with a diagnostic; users must not omit optional dependencies. npm owns native package installation, updates and removal. Windows builds use a static CRT.

## Update and removal

Close affected MCP/UI processes before replacing native files, especially on Windows. Update the standalone npm package using npm and marketplace plugins through their hosts. Update or remove the MCPB using Claude Desktop's Extensions settings. Keep its version aligned with the Code plugin. Running `setup` refreshes direct registrations and preserves the selected data root.

Run `rallysmith uninstall` from the global npm installation. The native command first removes unchanged owned integrations and restores replaced entries. If that step succeeds, the launcher waits for the native process to exit and removes the launcher and its platform package through npm. Owner edits can prevent integration removal. Saved data-root selection, databases, credentials, backups and host chats remain.

If you run the native executable directly, its `uninstall` command removes host integrations and skills. Remove marketplace plugins through the host's plugin manager.

## Validation and notices

```sh
npm test
npm run check:native
npm run test:native
python -m unittest discover -s tests/integration -v
npm run test:desktop
node packages/npm-launcher/test/native-smoke.mjs --native-build dist/native-build.json --release-dir /absolute/output
```

Native CI runs each target separately. Platform skips or binary-header fixtures do not qualify native execution. macOS requires its own passing runner and live host qualification. When UI source changes, run `pnpm test` and `pnpm ship` in `apps/dashboard/`, then rebuild the executable. See [apps/dashboard/README.md](../apps/dashboard/README.md).

Windows x64 CI checks the emitted MCPB's SHA-256 against the build result and retains the package and its checksum as workflow artifacts. CI retains the npm tarballs separately. The package checks and standalone npm smoke do not install the Desktop extension or exercise its live approval card.

Qualify the exact Windows x64 MCPB alongside the matching Code marketplace tarball in an authorized disposable Claude Desktop profile. Record both archive digests and the host and Code engine versions. Use a synthetic project and a shared disposable data root. Confirm there is one connected local review connector and record whether its opener was verified through host metadata or a native proof. Confirm the decision tool stays app-only and one owner click reaches the native server. Check that the originating Code chat can consume the exact approved proposal and a different chat or changed proposal cannot. Repeat with the default data-root resolution and a shared explicit override. Verify extension removal preserves the mailbox.

After fetching locked Cargo dependencies for the release matrix, refresh attribution with `python packaging/collect-cargo-notices.py`. The collector records upstream texts and hashes without downloading packages or exposing local source paths. Packages include the [project license](../LICENSE), [third-party notices](../packaging/notices/THIRD-PARTY-NOTICES.md) and dependency texts, excluding live data, local settings, logs and internal qualification notes. Follow the [release policy](release-policy.md) before publication.
