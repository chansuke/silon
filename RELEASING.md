# Releasing

The library crates are published to crates.io: `silon-core`,
`silon-introspect`, `silon-gpui`, `silon-ui` and `silon-mcp`. The examples
inherit `publish = false` from the workspace and are never published.

1. Bump `version` in `[workspace.package]` and the `version` of each `silon-*`
   entry in `[workspace.dependencies]` in `Cargo.toml` to the same value.
2. Check that every crate packages and builds from its tarball:

   ```sh
   cargo package --locked -p silon-core -p silon-introspect -p silon-gpui -p silon-ui -p silon-mcp
   ```

3. Publish them. Cargo uploads them in dependency order:

   ```sh
   cargo publish --locked -p silon-core -p silon-introspect -p silon-gpui -p silon-ui -p silon-mcp
   ```

4. Tag the release with a `silon-v` prefix, for example
   `git tag silon-v0.1.1 && git push origin silon-v0.1.1`. The old `v0.1.0` tag
   predates the first release and is not one.

A published version cannot be replaced, only yanked with `cargo yank`.
