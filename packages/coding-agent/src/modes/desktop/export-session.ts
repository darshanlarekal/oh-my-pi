import * as fs from "node:fs/promises";
import * as path from "node:path";
import { TempDir, isEexist, isEnoent, isEnotdir } from "@oh-my-pi/pi-utils";
import type { AgentSession } from "../../session/agent-session";

/** Publish the export only after it is complete. The in-window fallback never overwrites a file. */
export async function exportDesktopSession(
	session: Pick<AgentSession, "exportToHtml">,
	file: string,
	overwrite: boolean,
): Promise<string> {
	return exportDesktopFile(file, ".html", overwrite, pending => session.exportToHtml(pending));
}

export async function exportDesktopFile(
	file: string,
	extension: ".html" | ".jsonl",
	overwrite: boolean,
	write: (pending: string) => Promise<unknown>,
): Promise<string> {
	if (!path.isAbsolute(file)) throw new Error("Enter an absolute path for the export.");
	const destination = path.extname(file).toLowerCase() === extension ? file : `${file}${extension}`;
	let directory: TempDir;
	try {
		directory = await TempDir.create(path.join(path.dirname(destination), ".omp-export-"));
	} catch (error) {
		if (isEnoent(error) || isEnotdir(error)) throw new Error("The export folder does not exist.", { cause: error });
		throw error;
	}
	await using staging = directory;
	try {
		const pending = staging.join(`session${extension}`);
		await write(pending);
		if (overwrite && destination === file) await fs.rename(pending, destination);
		else await fs.link(pending, destination);
		return destination;
	} catch (error) {
		if (isEexist(error))
			throw new Error("A file with that name already exists. Choose a new name.", { cause: error });
		throw error;
	}
}
