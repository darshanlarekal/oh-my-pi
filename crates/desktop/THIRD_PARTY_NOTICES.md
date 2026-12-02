# Third-party notices

The desktop addon links the Rust dependencies recorded in `Cargo.lock`. Their
licenses are the ones declared by each crate; redistribute the notices those
licenses require.

Directly notable components:

- **Rune**, **rune-kit**, and **rune-theme-opencode**: [MIT license][rune-license].
- **Inter Variable**: SIL Open Font License 1.1. See the [Inter license][inter-license].
- **IBM Plex Mono** (Regular and Medium): SIL Open Font License 1.1. See the
  [IBM Plex Mono license][plex-license].

The desktop addon embeds the fonts supplied by `rune-theme-opencode`.

`cargo metadata --manifest-path crates/desktop/Cargo.toml --format-version 1`
lists the exact versions and declared licenses for a given lockfile.

[rune-license]: https://github.com/anomalyco/rune/blob/52f087ad5e5bbbc0c65b2c05275a571ffc0439ff/LICENSE
[inter-license]: https://github.com/anomalyco/rune/blob/52f087ad5e5bbbc0c65b2c05275a571ffc0439ff/themes/opencode/assets/fonts/Inter-LICENSE.txt
[plex-license]: https://github.com/anomalyco/rune/blob/52f087ad5e5bbbc0c65b2c05275a571ffc0439ff/themes/opencode/assets/fonts/IBMPlexMono-LICENSE.txt
