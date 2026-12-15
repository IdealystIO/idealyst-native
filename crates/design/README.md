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
