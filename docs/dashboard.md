# Dashboard app (React)

The owner's workspace page uses React + TypeScript with Vite. This app lives in
`apps/dashboard/`. The native executable embeds the dashboard staged by `pnpm ship`
under the repository's ignored `dist/native-resources/dashboard/` directory.
Rebuild the Rust executable after shipping the page to include the updated dashboard.

## How it ships

`pnpm build` type-checks, bundles, and runs `scripts/package-page.mjs`, which writes:

| File | Goes to | Notes |
|---|---|---|
| `dist/page/runtime.html` | `../../dist/native-resources/dashboard/runtime.html` | Page shell with the CSS inlined and the native app's placeholders (`__NONCE__`, `__CONNECT__`, `<!--SESSION-->`, `<!--SNAPSHOT-->`, `<!--APP-->`). |
| `dist/page/runtime.js` | `../../dist/native-resources/dashboard/runtime.js` | One classic script (IIFE), inserted at `<!--APP-->` inside the nonce'd `<script>`. |
| `dist/page/bundled-notices.md` | `../../packaging/notices/THIRD-PARTY-NOTICES.md` | License texts of the JavaScript and stylesheet dependencies recorded by a plugin in `vite.config.ts`. The build fails on a license outside MIT, 0BSD, ISC, BSD or Apache-2.0. |

`pnpm ship` updates the notice section and runs `../../packaging/prepare-native-resources.mjs`,
which stages the dashboard together with the shared skills and brand assets. The native build
embeds these resources; it does not run the dashboard build from Cargo. Build or ship the dashboard
before rebuilding Rust. The page keeps the same Content-Security-Policy: no external resources,
scripts only via the per-launch nonce, `connect-src` limited to the local app.

## Rules kept from the vanilla page

- Agent and mailbox text is untrusted: React renders it as text; `tests/security.test.ts` fails if
  app code writes raw HTML or reaches the network.
- Writes go through `/api/task`, `/api/task/create` and `/api/stop` with the per-launch CSRF
  header and `expected_revision`; a conflict rereads the workspace.
- Honest states: "Review requested · no verdict recorded", "Reported complete · not independently
  verified", Done needs reported evidence, Deferred needs a blocker, bounded-snapshot notices only
  when data was cut off, a static snapshot never offers editing.

## Source layout

- `src/main.tsx` loads the embedded session and snapshot; `src/App.tsx` selects the browser or snapshot router.
- `src/app/` contains route definitions, route helpers, filters and the workspace page.
- `src/features/` groups the activity, board, messages, projects, search, tasks and team views.
- `src/components/` contains shared dashboard components; `src/components/ui/` contains shadcn components.
- `src/hooks/` holds custom hooks, `src/data/` handles workspace data and `src/fixtures/` contains the synthetic workspace.
- Tests live alongside their subjects. `src/App.test.tsx` covers whole-app flows and `tests/` holds project-wide checks.
- `src/index.css` retains the dashboard theme and imports Tailwind utilities without Preflight. The dashboard uses shadcn buttons, badges, inputs, labels and text areas with that theme.

## Develop

Uses pnpm (version pinned in `package.json`'s `packageManager`; `corepack enable` provides it).

```bash
pnpm install --frozen-lockfile
pnpm dev        # http://127.0.0.1:5173 with the synthetic fixture in src/fixtures/workspace.fixture.ts
pnpm test       # Vitest + Testing Library (jsdom)
pnpm build
pnpm ship       # build, update notices, then stage ../../dist/native-resources
```

**Messages** opens **By sender** with all participants and their message counts. The route table lists recipients who have messages from the selected sender. **By recipient** shows the same breakdown for incoming messages. Each panel has its own **Pending only** switch. The route switch shows only rows with pending messages and keeps the full delivery counts for those rows. Click a route count to open its messages. Blue shows the total, purple shows messages awaiting receipt, amber shows messages awaiting acknowledgment, and green shows acknowledged messages. **Message list** has delivery-state and route filters. The development fixture includes sample bodies you can open with **View message**.

Dependency versions are pinned exactly in `package.json` and locked in `pnpm-lock.yaml`.
`pnpm-workspace.yaml` only accepts versions published at least 3 days ago and lets no
dependency run install scripts. If an install reports a version as too new, pin the newest
release older than that instead of adding an exemption.

The project header, board controls, and lanes share one panel that fits the window. The header and controls stay in place while each lane scrolls vertically beneath its own header. Drag an empty area of the board with the primary mouse button to pan horizontally, or use its horizontal scrollbar. Each blocked task has a badge with a shortened title above the lanes. Select a badge to open the task details. Cards and blocked badges can still be dragged between lanes in an editable session.

Use a lane's panel icon to collapse it to a narrow strip showing its name and task count. Select the strip to expand it. In **Columns**, uncheck a lane to hide it entirely. Recheck it to restore its previous width, or select **Show all columns**.

Projects, teams and workspace views use React Router and support bookmarks and browser back and forward navigation. The live dashboard uses browser paths such as `/projects/<project-id>/teams/<team-id>/board`; opening one still requires the browser session established by the private startup link. Disconnected HTML snapshots use hash routing with equivalent `#/projects/...` links so their navigation stays within the exported file.

Visible labels, tooltips, accessible descriptions, filters and notifications use project, team and member names or task titles. Missing names use readable fallbacks such as “Unnamed member”; IDs stay internal to lookup keys, navigation and API requests. Referenced IDs inside displayed status text resolve to authorized names or a generic reference label. Opening a task preserves its stored content unless the user changes it.

Live Activity reads authenticated `/api/activity` pages of 50 entries for the selected project/team and filters. Scrolling near the end loads the next page; **Load more activity** provides the same action for keyboard use or browsers without intersection observation. Filtering searches stored history before selecting a page. New activity merges into the visible list while older loaded pages remain available; failed requests preserve the list and offer Retry. The Activity count has a `+` while more entries are available. Agent views and disconnected exports retain their snapshot bounds; an exported Activity limitation appears only inside Activity, never as an activity warning on the Board.
