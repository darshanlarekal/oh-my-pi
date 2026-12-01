export interface EmbeddedDesktopAddonFile {
	filename: string;
	size: number;
	hash: string;
	zstdPath: string;
}

export interface EmbeddedDesktopAddon {
	platformTag: string;
	version: string;
	file: EmbeddedDesktopAddonFile;
}

export declare const embeddedDesktopAddon: EmbeddedDesktopAddon | null;
