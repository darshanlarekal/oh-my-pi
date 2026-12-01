import * as fs from "node:fs/promises";
import * as path from "node:path";

const ZSTD_LEVEL = 19;

export interface DesktopEmbedTarget {
	readonly platform: string;
	readonly arch: string;
}

/**
 * Build the in-memory `Bun.build({ files })` overrides for a desktop-enabled
 * standalone binary: the compressed addon and a manifest replacing the
 * checked-in null `src/modes/desktop/embedded-addon.js`. The runtime
 * materializes the addon once and both threads open that path.
 */
export async function embeddedDesktopFiles({
	platform,
	arch,
}: DesktopEmbedTarget): Promise<Record<string, string | Uint8Array>> {
	const platformTag = `${platform}-${arch}`;
	const filename = `omp-desktop.${platformTag}.node`;
	const distDir = path.join(import.meta.dir, "../dist");
	const addonPath = path.join(distDir, filename);
	let bytes: Buffer;
	try {
		bytes = await fs.readFile(addonPath);
	} catch (error) {
		if ((error as NodeJS.ErrnoException).code !== "ENOENT") throw error;
		throw new Error(
			`No desktop addon found for ${platformTag}: expected ${addonPath}. Run \`bun run build:desktop\`.`,
		);
	}
	const frame = await Bun.zstdCompress(bytes, { level: ZSTD_LEVEL });
	const hash = Bun.hash.xxHash64(bytes).toString(16).padStart(16, "0");
	const sourceDir = await fs.realpath(path.join(import.meta.dir, "../src/modes/desktop"));
	const manifest = `import zstdPath from ${JSON.stringify(`./${filename}.zst`)} with { type: "file" };

export const embeddedDesktopAddon = {
	platformTag: ${JSON.stringify(platformTag)},
	version: ${JSON.stringify(hash)},
	file: { filename: ${JSON.stringify(filename)}, size: ${bytes.length}, hash: ${JSON.stringify(hash)}, zstdPath },
};
`;
	return {
		[path.join(sourceDir, `${filename}.zst`)]: frame,
		[path.join(sourceDir, "embedded-addon.js")]: manifest,
	};
}
