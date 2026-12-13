# Building a web app without the CLI

An idealyst web app builds with plain `cargo build`. What cargo produces is
not yet a page: backend-web's JS bindings ride inside the module and come
out in a packaging pass, and a deployable bundle wants an `index.html`,
content-addressed files, the service worker the app's SDKs contribute, and
icons. `idealyst-pack web` does all of that from the built `.wasm`, with the
same code `idealyst build --web` runs after its own cargo build.

```
cargo install pack --registry idealyst     # installs `idealyst-pack`
```

## Configure cargo once

```toml
# .cargo/config.toml (in the app's workspace)
[target.wasm32-unknown-unknown]
rustflags = [
  "-C", "target-feature=+simd128",
  # Split the module at its lazy boundaries (`#[component(lazy)]`, lazy
  # screens). Or "link-arg=--export-table" to ship lazy code in the main
  # module instead.
  "-C", "link-arg=--emit-relocs",
]
runner = "idealyst-pack web --serve"
```

The app crate's `src/main.rs` is `idealyst::entry!(my_app)`, as
`idealyst new` writes it.

## Build, preview, ship

```
cargo run --target wasm32-unknown-unknown            # build, package, serve on 127.0.0.1:8080
cargo run --target wasm32-unknown-unknown --release -- --out dist/web
```

As the runner, `idealyst-pack web` gets the module's path from cargo and
finds the app in the workspace by its bin name. By hand:

```
cargo build --target wasm32-unknown-unknown --release
idealyst-pack web target/wasm32-unknown-unknown/release/my-app.wasm --out dist/web
```

The bundle in `--out` (default: `<bin>-web` beside the module, inside
`target/`) is what to deploy: `index.html` (the crate's own `index.html`, or
a default one), `pkg/` with every file named by its content
hash, the composed service worker, `.well-known` files and the favicon set,
all from the app's `[package.metadata.idealyst]`. Serve `pkg/` with
`Cache-Control: immutable` and `index.html` with `no-cache`.

Options: `--release` / `--debug` (default: whether the module is under a
`release` directory), `--split` / `--no-split` (default: split when the
module carries relocations), `--gzip`, `--brotli`, `--manifest-path`,
`--serve[=ADDR]`. A module that cannot be packaged as asked (lazy code and
neither link arg) is refused with the line to add.

## Premint

Preminted styles (`docs/styling.md`, "Preminted styles") need the app's own
dump bin:

```rust
// src/bin/premint-dump.rs   (depends on `premint-dump`)
fn main() {
    premint_dump::run(my_app::register_scene_extensions, my_app::app, std::env::args().nth(1).unwrap())
}
```

Build the wasm with `--cfg idealyst_premint` too, then
`idealyst-pack web <module> --premint premint-dump`: it builds and runs the
dump bin natively with `--cfg idealyst_premint_dump` (in its own target
dir) and links the stylesheet. `idealyst-pack premint --out premint.css`
writes the stylesheet alone, for a server that renders pages
(`docs/ssr.md`).

## What stays in the CLI

Hot reload and hot patching, the runtime server, the Robot relay, the MCP
catalog and `idealyst test` are development tools and need `idealyst dev`.
`crates/tools/pack/tests/web_e2e.rs` builds `examples/baseline` with plain
cargo, packages and serves it with `idealyst-pack`, and checks it mounts in
headless Chrome, split and unsplit.
