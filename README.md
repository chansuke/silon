<p align="center">
  <img src="https://raw.githubusercontent.com/chansuke/silon/main/assets/banner.png" alt="Silon: deterministic desktop apps on GPUI, built with The Elm Architecture" width="800">
</p>

[![CI](https://img.shields.io/github/actions/workflow/status/chansuke/silon/ci.yml?branch=main&label=CI&labelColor=3A3F48)](https://github.com/chansuke/silon/actions/workflows/ci.yml)
[![License: 0BSD](https://img.shields.io/badge/license-0BSD-3B4CE0?labelColor=3A3F48)](#license)
[![Pull requests: not accepted](https://img.shields.io/badge/pull%20requests-not%20accepted-5B616E?labelColor=3A3F48)](https://github.com/chansuke/silon/blob/main/CONTRIBUTING.md)

A deterministic desktop application framework on top of
[GPUI](https://www.gpui.rs/), using The Elm Architecture. Business logic is a
pure `update` function that tests run without a window, and a running app can
expose its state and actions to coding agents over HTTP or MCP.

## Crates

| Crate | What it holds |
| --- | --- |
| `silon-core` | `Feature`, `Command`, `EffectRunner`, `TestHarness`. No GPUI, no IO. |
| `silon-gpui` | `Store`, `Dispatcher`, `FeatureView`, `FeatureRoot`, `WindowSlot`. |
| `silon-introspect` | The HTTP API, behind the `introspect` feature of `silon-gpui`. |
| `silon-mcp` | An MCP server over stdio that forwards to the HTTP API. |
| `silon-ui` | Theme tokens and primitives (`KeyCapture`, `SizeObserver`, `TextGrid`, ...). The `components` feature adds `TextInput`. |

The architecture rules are in [AGENTS.md](https://github.com/chansuke/silon/blob/main/AGENTS.md).

## Use in your app

Split the app into a `<app>-core` crate with the pure logic and an `<app>-app`
crate with the window, as AGENTS.md describes:

```sh
cargo add silon-core                                   # in <app>-core
cargo add silon-gpui silon-ui gpui@0.2   # in <app>-app
cargo install silon-mcp                  # the MCP server for agents
```

To serve the HTTP API, give `<app>-app` an `introspect` feature that turns on
`silon-gpui/introspect`, as the examples do.

Test `<app>-core` headlessly with `silon_core::TestHarness`:

```rust
let mut harness = silon_core::TestHarness::<Counter>::new(CounterState::default());
harness.send(CounterAction::Increment);
assert_eq!(harness.state.count, 1);
assert_eq!(harness.take_effects(), vec![CounterEffect::Persist(1)]);
assert!(harness.subscriptions().is_empty());
```

## Build and run

```sh
nix develop
cargo test --workspace --all-features
cargo run -p counter-app --features introspect   # HTTP API on 127.0.0.1:3737
```

`inspector-app` travels through the history of any of these apps while they
run. It shows what each action changed, sends actions, and copies a session as
a Rust test that checks the state and the effects of each action. Start an app with its `introspect` feature, then the inspector:

```sh
cargo run -p todo-app --features introspect
cargo run -p inspector-app   # or with another address: -- 127.0.0.1:3738
```

`herdboard-app` shows the terminals of a running
[herdr-core](https://github.com/herdrdev/herdr-core). Click a live terminal's
screen to type into it.
Pass the socket path as the first argument, or it uses `HC_SOCKET` or the default
path of the `HC_SESSION` session.

`terminal-app` is a terminal: your shell in a PTY, with
[libghostty-vt](https://ghostty.org) as the VT emulator and Silon for the
window. On Linux it builds libghostty-vt with Zig 0.17, which the dev shell
provides.

`timetrack-app` tracks time: start and stop a timer, group the entries by
day, and total them per project for today and this week. It keeps them in
`$XDG_DATA_HOME/silon-timetrack/entries.json`, or in the file `TIMETRACK_FILE`
names.

On a Linux distribution other than NixOS, GPUI cannot find the host's Vulkan
drivers from the Nix shell. Use nixGL, or Mesa's software renderer:

```sh
export VK_DRIVER_FILES=$(nix build --no-link --print-out-paths nixpkgs#mesa)/share/vulkan/icd.d/lvp_icd.x86_64.json
```

## Introspection

Apps serve on `127.0.0.1:3737`. To run several at once, give the others another
loopback address in `SILON_INTROSPECT_ADDR`. The server answers only requests
sent to `localhost` or a loopback IP, and refuses browser pages from other
sites, so a web page cannot drive the app.

```sh
curl http://127.0.0.1:3737/state/counter
curl -X POST http://127.0.0.1:3737/dispatch/counter -H 'Content-Type: application/json' -d '"Increment"'
curl 'http://127.0.0.1:3737/replay/counter?through=3'
```

If `update` panics, the app writes its history and the action to a file in the
temporary directory. The next run serves them at `/crash/counter`.

To use it from an agent, register `silon-mcp`, for example with Claude Code:

```sh
cargo install silon-mcp
claude mcp add silon -- silon-mcp
```

From this repository, `cargo build -p silon-mcp` builds it in `target/debug`.

## Contributing

Silon does not accept pull requests. Bug reports are welcome as issues. See
[CONTRIBUTING.md](https://github.com/chansuke/silon/blob/main/CONTRIBUTING.md) and [SECURITY.md](https://github.com/chansuke/silon/blob/main/SECURITY.md).

## License

[0BSD](https://github.com/chansuke/silon/blob/main/LICENSE). You can use, copy, modify and distribute Silon without
attribution.
