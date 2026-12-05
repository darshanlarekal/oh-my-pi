import * as os from "node:os";
import * as path from "node:path";
import { ptree } from "@oh-my-pi/pi-utils";
import { isCompiledBinary } from "@oh-my-pi/pi-utils/env";

const HANDLER = "omp-desktop-session.desktop";

export async function registerDesktopSessionLinks(): Promise<void> {
	if (process.platform !== "linux" || process.arch !== "x64" || !isCompiledBinary()) {
		throw new Error("Register session links from the installed Linux x64 desktop binary.");
	}
	if (/[\u0000-\u001f]/u.test(process.execPath))
		throw new Error("Move the desktop binary to a path without control characters first.");
	const home = process.env.XDG_DATA_HOME;
	const data = home && path.isAbsolute(home) ? home : path.join(os.homedir(), ".local", "share");
	// Desktop Entry string escaping precedes Exec argument quoting; literal % is an Exec field escape.
	const executable = process.execPath
		.replace(/%/g, "%%")
		.replace(/["`$\\]/g, character => `\\${character}`)
		.replace(/\\/g, "\\\\");
	await Bun.write(
		path.join(data, "applications", HANDLER),
		[
			"[Desktop Entry]",
			"Type=Application",
			"Name=oh-my-pi Desktop (session links)",
			"NoDisplay=true",
			`Exec="${executable}" desktop %u`,
			"MimeType=x-scheme-handler/omp;",
			"",
		].join("\n"),
	);
	await ptree.exec(["xdg-mime", "default", HANDLER, "x-scheme-handler/omp"], { timeout: 5_000 });
}
