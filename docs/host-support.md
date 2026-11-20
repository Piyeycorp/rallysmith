# Host and platform qualification

Rallysmith uses the same native program for Codex, Claude and the owner dashboard. Platform support and host integration are separate checks: passing a Linux installer test does not qualify Claude Desktop there. Unsupported capabilities must be reported rather than substituted or bypassed.

## Native platform status

| Target | Implementation | Qualification |
|---|---|---|
| Windows x64 | Private ACL storage; static CRT; native setup; npm platform package | Debug/release runtime suites and optimized offline npm package roundtrip checked; clean-machine release qualification remains separate |
| Linux x64 (glibc) | POSIX ownership/modes, XDG data path, native browser launcher/setup, npm platform package | Debug/release Rust and applicable Python checks on Debian 12; both native npm packages and headless UI checked on Debian 13; Desktop host qualification remains separate |
| macOS arm64/x64 | POSIX ownership/modes plus extended ACL rejection, Application Support paths, native browser launcher, npm setup | Native debug/release runtime suites, applicable Python checks, npm packaging and installed-binary smoke passed on both architectures; Desktop host qualification remains separate |
| Windows/Linux arm64 | Asset selection and build-format checks | No native runtime qualification or release asset claimed |

The native CI matrix covers Windows x64, Linux x64, macOS arm64 and macOS x64 with Rust 1.97.1. All four targets passed their builds, debug/release Rust tests, applicable Python suites, npm package tests and actual installed-binary smoke checks in [native verification run 44026000573](https://github.com/Piyeycorp/rallysmith/actions/runs/44026000573). Each release candidate must pass that matrix; this does not qualify untested Desktop host behavior. Missing platform packages fail visibly.

Fresh Windows setup uses `%LOCALAPPDATA%/Rallysmith/data/mailbox`. The macOS default is `~/Library/Application Support/Rallysmith`, and the Linux default is `${XDG_DATA_HOME:-~/.local/share}/Rallysmith`. Setup preserves the saved data location and existing Windows mailboxes at the original location.

The Rallysmith desktop dashboard is separate from the Codex and Claude Desktop hosts. It uses WebView2 on Windows, the macOS system webview, or WebKitGTK 4.1 on Linux. The native verification matrix builds the shell, and each advertised platform needs an interactive desktop launch and shutdown check. See the [Tauri system requirements](https://v2.tauri.app/start/prerequisites/#system-dependencies).

## Host capabilities

| Capability | Codex Desktop | Claude Desktop local Code chats |
|---|---|---|
| MCP startup | `rallysmith codex`, from project workspace | `rallysmith claude-code`, from project workspace |
| Manager setup/join | Native review includes names, roster and full rules | The Desktop owner-review connection serves the card. The active manager chat waits for the card decision. |
| New team members | Native tools open independent chats in same project | Native tools open independent child chats |
| Binding/onboarding | Saved thread and launch evidence checked | Saved Desktop/Code session and parent/startup evidence checked |
| Rules/readiness | Each chat adopts its own current revision | Each chat adopts its own current revision |
| Recovery | Same saved chat recovers its identity | Same saved chat recovers its identity |
| Automatic wake | Not provided | Not provided |

Windows Desktop flows have previous live-chat evidence. macOS Desktop session paths are implemented but require fresh live host qualification. Linux has no claimed Claude Desktop session-record path; independent Claude Code CLI workflows remain distinct. The program does not guess a Desktop binding when host evidence is unavailable.

Host plugins bundle MCP configuration and the same five skills. Account-wide npm setup installs a local Codex plugin when the Codex CLI supports it. Native setup supports direct registrations and rejects duplicate plugin routes. Claude Desktop's owner-UI connection can be selected independently on Windows/macOS and is auto-detected when its standard config already exists. Code and owner-UI contexts use the same executable and database. Top-level Desktop chats do not automatically import Code filesystem skills. See [configuration](usage.md#claude-review-connector).

Explicit CLI adapters support saved independent Codex/Claude Code sessions and may require operator confirmations. They do not guarantee attachment to an active writer, active-turn steering or sidebar nesting. Optional Codex CLI wake is operator-controlled and rejects Desktop bindings.

Readiness means saved bindings and rule adoption, not proof that a chat is running. A stored message cannot wake an idle manager. Use an explicit follow-up when retrieval is needed.

## Release qualification

Public npm builds are available for Windows x64 and Linux x64. The checked Linux x64 candidate imports glibc symbols through version 2.34 and requires the system C, math and GCC support libraries. An Alpine/musl build and older distributions are not qualified. Native macOS CI exercises the storage FFI and npm runtime, but does not qualify live Desktop host approvals. Linux mailbox/package checks likewise do not qualify native Desktop host behavior. Keep per-candidate logs and internal qualification records outside the source tree; qualify each native target before adding its release asset.

The trust boundary is the local operating-system account. Malicious same-user processes and encryption at rest remain outside the isolation promise. Credentials, live data, diagnostics and private session records do not belong in the package.
