# Third-party notices

The desktop addon links the Rust dependencies recorded in `Cargo.lock`. Their
licenses are the ones declared by each crate; redistribute the notices those
licenses require.

Directly notable components:

- **Rune** and **rune-kit** - MIT. <https://github.com/anomalyco/rune>
- **Inter** - SIL Open Font License 1.1. Embedded by `rune-text`'s
  `embedded-fonts` feature and used as the default UI face.
  <https://github.com/rsms/inter>

`cargo metadata --manifest-path crates/desktop/Cargo.toml --format-version 1`
lists the exact versions and declared licenses for a given lockfile.
