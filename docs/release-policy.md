# Release and recovery policy

The executable supports authorized project content. The npm installer and native platform implementations require target-specific qualification before public distribution. A production release must identify its supported Codex/Claude entrypoints and versions, exact source revision, executable and lockfile hashes, runtime prerequisites, distribution channel and known limits.

## Build candidate

Use a clean reviewed source tree and locked dependencies. Rebuild the embedded UI when its source changes, then build the executable. Stage each candidate in a fresh directory outside repositories, check its complete file manifest and verify that both host packages refer to the same executable.

Use `node packaging/build-native.mjs` for distributable native builds. It remaps build-machine source paths, retains target-specific linker configuration and rejects detected local paths in the executable. Package only the resulting checked executable. Inspect the packaged binary too; compiler remapping does not cover every possible linker-generated or independently embedded string.

`build-release.mjs` packages the Windows x64 marketplace plugin with the validated native executables and prepares exact-version npm catalogs under `OUTPUT/distribution`. Source templates remain neutral on `main`. Publish the qualified marketplace package to npm before updating `.agents/plugins/marketplace.json` and `.claude-plugin/marketplace.json` on `main`. Validate the packed plugin and generated catalogs, and keep version pins aligned. Artifact preparation does not publish or configure installed hosts.

Run the complete available Rust, Python and React suites against the candidate, including applicable native console, owner review, access boundaries, invitation replay, recovery, message/artifact and board checks. Record environment failures accurately; previous results do not qualify a changed candidate.

A distributable needs a separately validated recipient-local layout and installation process. Do not publish an existing personal installation or preview bundle as a relocatable release.

## Update and recovery

npm owns executable package versions; host plugin managers own plugin versions. Close active native invocations before replacing packages, especially on Windows. Keep matching pinned versions across root/platform npm packages, plugins and direct registrations. Refresh direct registrations with the new native `setup` command. Keep mailbox data outside the application bundle, with its selected location saved independently of integration removal. Rehearse project-scoped backup and restore in disposable private storage and verify that other projects survive. Unsupported schemas must fail visibly; there is no implicit legacy-data conversion.

Stop affected invocations before removing a checked package. Remove only that package's host registrations and files; user mailboxes, exported snapshots and host chat histories have a separate lifecycle. Follow [backup and restore](usage.md#backup-and-restore) before any owner-authorized data change.

Native setup rolls back detected in-process write failures and preserves detected concurrent owner edits; it does not claim atomic multi-file recovery across power loss. Inspect `setup-status` after an interrupted operation. Exact-source native build/runtime checks and a same-version npm repair test do not establish a future schema upgrade path.

## Distribution gates

- Verify the actual shipped components, applicable licenses/notices and toolchain/runtime requirements.
- Qualify native execution, installation/removal and upgrades separately for every advertised OS/architecture and host. A Windows build or mocked path test cannot qualify macOS/Linux. Native CI must pass before publishing each target.
- Verify host identity/review behavior and supported lifecycle on named host versions.
- Keep credentials, live data, logs, private session identifiers, machine-specific paths and internal development records out of the public tree and package.
- Validate the exact distributable artifact, not only a development executable.

Rallysmith uses the trusted operating-system account boundary. Same-user malicious process isolation and encryption at rest are not implemented. Public publication, service installation and adoption in another project are separate operator actions.

## Tagged npm and GitHub releases

The publish workflow builds and checks the exact tagged commit through the four native CI jobs. It publishes only the current public npm targets, Windows x64 and Linux x64, and the launcher. A green macOS job does not add macOS to the public release. It does not publish the Windows marketplace plugin, its catalogs, or the Claude review bundle.

One-time setup (repository and npm maintainers):

1. Protect `main` and the `v*` tags so only authorized maintainers can create release tags and tags cannot be moved or deleted. Create the GitHub environment `npm-release` and restrict deployment to release tags; require a reviewer there if an additional approval is desired.
2. On npm, configure a [Trusted Publisher](https://docs.npmjs.com/trusted-publishers/) for each of `rallysmith`, `@piyeycorp/rallysmith-win32-x64` and `@piyeycorp/rallysmith-linux-x64`: owner `Piyeycorp`, repository `rallysmith`, workflow filename `release.yml`, environment `npm-release`, and allow publishing. An unpublished package must first be established through npm. Do not add an npm token to the workflow.

To rehearse, run **Publish Rallysmith** manually from `main`. It runs the same verification and checks the same tarballs without publishing or using npm credentials. To release, bump all package and runtime version pins together, qualify the candidate for the advertised targets, merge the reviewed change to `main`, then push an exact `vX.Y.Z` tag for that commit. Pushing a matching tag requests public publication. Do not reuse an npm version for changed bytes.

The workflow publishes the exact tested platform tarballs first and the launcher last. After confirming npm registry integrity, it attaches the same tarballs and SHA-256 sums to a GitHub Release. Run one release tag at a time. If publication stops partway through, use **Re-run failed jobs** on that Actions run to reuse the existing artifacts. It checks existing packages/assets by digest without overwriting them; a digest conflict requires maintainers to investigate. Do not move the tag or retry from a different build.
