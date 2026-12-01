#!/usr/bin/env bun
/**
 * Build the Linux x64 desktop addon and install it where the source launcher
 * looks for it (`packages/coding-agent/dist`). The crate is its own workspace
 * and lockfile; this script never touches the CLI addon or the root lockfile.
 */
import * as fs from "node:fs/promises";
import * as path from "node:path";
import { $ } from "bun";

const repoRoot = path.join(import.meta.dir, "..");
const crateDir = path.join(repoRoot, "crates/desktop");
const distDir = path.join(repoRoot, "packages/coding-agent/dist");

if (process.platform !== "linux" || process.arch !== "x64") {
	throw new Error("omp desktop currently builds for Linux x64 only");
}

const release = Bun.env.OMP_DESKTOP_PROFILE === "release";
const profile = release ? "release" : "dev";
console.log(`Building omp-desktop (${profile})…`);
const manifest = path.join(crateDir, "Cargo.toml");
if (release) await $`cargo build --manifest-path ${manifest} --release`.cwd(repoRoot);
else await $`cargo build --manifest-path ${manifest}`.cwd(repoRoot);

const source = path.join(crateDir, "target", release ? "release" : "debug", "libomp_desktop.so");
const target = path.join(distDir, `omp-desktop.${process.platform}-${process.arch}.node`);
await fs.mkdir(distDir, { recursive: true });
await fs.copyFile(source, `${target}.tmp`);
await fs.rename(`${target}.tmp`, target);
console.log(`Installed ${path.relative(repoRoot, target)}`);
