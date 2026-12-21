# Dashboard (web)

React + Vite app served by the daemon. `npm run build` writes `../internal/dashboard/dist`.

## Commands

- `npm run typecheck`, `npm test` (vitest), `npm run build`.
- `npm run fixtures`: dev server on fake data, port 5174 (`npm run fixtures -- --port 5180` to change it).
  It sets `BC_FIXTURES=1`: `/api` is answered by `dev/fixtures/` and never proxied to a daemon.
  Unknown `/api` routes return 404.
- `npm run dev`: normal dev server, proxies `/api` to `BC_DASHBOARD_PORT` (default 7777).

## Fixture scenarios

Open `http://127.0.0.1:5174/__fixtures` and pick one (sets a cookie), or start with
`BC_FIXTURE_SCENARIO=big-plan npm run fixtures`.

- `default`: two projects, a small plan, a running agent and an agent question.
- `big-plan`: 14 stages with branches (Jerarquía, Property, Structures, Units…), mixed states.
- `running`: running plan with a live tests delegation and a long transcript.
- `attention`: failed, blocked and waiting stages, a gate, a merge conflict, a permission request, subagents.
- `empty`: no projects. `error`: `/api/snapshot` returns 500.

Gallery of every ui component in its states: `http://127.0.0.1:5174/dev/gallery.html?theme=dark` (or `light`).

Nothing under `dev/` is in the production bundle (the build input is `index.html` only).

## UI kit (`src/ui`)

Screens import from `src/ui` (index.ts), not from `radix-ui` or `lucide-react` directly.
Components: Button, IconButton, Select, Input, Textarea, Checkbox, Switch, RadioGroup (Choice),
Field, Section, Tabs, Dialog, Menu, Tooltip, Badge, Card, EmptyState; helpers useSave, useLoad,
StatusLine, ChipList, OrderedChecklist, KeyValueRows. `components/settings/controls.tsx` re-exports them.

## Styles (`src/styles`)

`index.css` imports the area files in cascade order. Each area has one owner:

- `tokens.css`: colours (dark default, light overrides), spacing, radius, type scale, control heights.
- `base.css`: reset, typography, focus ring, reduced motion.
- `ui.css`: primitives (buttons, badges, chips, choices, fields, tabs, status text, lists, ui-* controls).
- `overlay.css`: dialogs, menus, tooltips, prompt dialog.
- `shell.css`: app grid (columns are owned by the plan/console layout), narrow-screen shell rules. Its sidebar rules are superseded by `sidebar.css`.
- `sidebar.css`: sidebar, project list, footer, icon rail (`.app.rail`). Sizes come from `--sidebar-w` and `--rail-w`; it sets no grid columns.
- `project.css`: project page, agent lanes, trace sparklines, delegations, finished agents.
- `canvas.css`: plan canvas (nodes, edges, gates, step chips, finish column).
- `plan.css`: plan page, big board, settings columns, stage panel, steps form.
- `panels.css`: shared panels used by plan, console and settings: compact picker, pipeline editor (`pl-*`), agent questions, live state. Container queries, so they fit a 360px console.
- `activity.css`: activity feed.
- `console.css`: agent console panel, terminal, composer, decisions, questions, switch-agent.
- `transcript.css`: headless transcript (filter chips, command runs, results, kill button). Size container, works from 360px.
- `settings.css`: settings screens: page and section nav, cards, form grid, prompts, backends.

Add new rules to the file of the area they belong to. Anything shared goes to `ui.css`.
