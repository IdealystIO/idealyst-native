+++
# generated from crates/keep/docs/src/pages by `cargo run -p docs-build -- export`
title = "Keep a value"
order = 40
tags = ["save", "sdk"]
+++

# Keep

Keep a value.

Links to the same guide, [[keep-apart]],
a page of the site and [the web](https://example.com).

```toml
[dependencies]
keep = { version = "2", registry = "idealyst" }
```

```rust
keep::register(registry);
```

## Use it

```rust
#[component]
pub fn Counter() -> Element {
    ui! { text { "0" } }
}
```

- One.
  Still one.

```toml
keep = "2"
```

````rust
/// A fence in it: ```rust
fn plain() {}
````

A value moving from one box to the next.

| Platform | How |
|---|---|
| Web | localStorage |
| iOS | NSUserDefaults \| a file |
| Android | Not supported |
| macOS | Not supported |
| Windows | Not supported |
| Linux | Not supported |

## Limits

> **Warning.** Text only.
>
> Plain text.

> It is small.

## API

### keep

```rust
pub fn keep(value: &str) -> Result<(), String>
```

Keeps `value`.

### Store

```rust
pub trait Store
```

Where values go.

- `fn get(&self, key: &str) -> Option<String>`: The value at `key`, if there is one.
- `fn clear(&self)`

# More

A page.

## Deep

Text.
