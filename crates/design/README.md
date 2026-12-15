# Designing screens

Use `design_new` with `kind: "screen"`, a PascalCase name and a layout.
Each screen starts with a Page and a PageHeader. Use the stable node ids
below as targets for `design_edit`.

| Layout | Where to put content |
| --- | --- |
| `content` (default) | Add sections to `body`. The page scrolls. |
| `table` | Put a scrolling collection in `body`. |
| `blank` | Give `body` its own layout and scrolling. |
| `split_nav` | Put destinations in `first` and the selection in `second`. Set `split.open` to show the selection on phones. |
| `split_detail` | Put the record in `first` and its companion panel in `second`. |
| `inspector` | Put the canvas in `first` and its inspector in `second`. Drive `split.open` from the selection. |
| `flow` | Set `flow.steps` to a list of FlowStep records and `flow.current` to a zero-based index. Put the current step in `body` and its pinned controls in `actions`. |

SplitView and Flow occupy a Blank page. They control their own scrolling
and breakpoints. See the [layout rules](../ui/idea-ui-layout/RULES.md)
and the [fixture models](fixture/design).

Run `cargo test -p design-fixture --test records` to check the layout
models and generated screens. Set `DESIGN_FIXTURE_WRITE=1` to regenerate
these files from the test cases, then rerun without it to check the result.

## Apps

Create each screen first. Pass `kind: "app"`, a PascalCase name, a
`navigator` and `routes` to `design_new`. For example, the fixture's
[workspace](fixture/design/workspace.app.json) opens Projects first.

```json
{
  "kind": "app",
  "name": "Workspace",
  "navigator": "swap",
  "routes": [
    {"id":"projects", "path":"/", "label":"Projects", "screen":"design/projects.screen.json"},
    {"id":"setup", "path":"/setup", "label":"Setup", "screen":"design/setup.screen.json"}
  ]
}
```

Each route references a distinct screen under the project root, with
its default generated module in `src/design`. Use unique ids and static
paths. The first destination is the initial screen. A deep link selects
its matching screen. AppFrame pins the sidebar on desktop. On smaller
screens `swap` shows tabs and keeps selection history, while
[`stack`](fixture/design/portfolio.app.json) shows a drawer toggle and
pushes each selection.

A screen handler can use `{"navigate":"setup"}` or `{"navigate":"back"}`.
Check the app to validate the targets across files. A standalone screen
has no navigator. Use `design_edit` with `set_file` for the app's
`routes`, `navigator` or `name`, and edit screen nodes in their own file.
Pass a route id or path as `route` to `design_preview` for a still of the
selected screen in the frame. A theme probe inspects the selected screen.
Generating the app generates all referenced screens and the frame together,
preserving existing slot modules. The app crate needs `runtime-vocabulary`
for navigator builders alongside the kit and framework author surface.

Run `cargo test -p design-fixture --test apps --test input` to exercise
deep links, preview parity, invalid references and Back.
