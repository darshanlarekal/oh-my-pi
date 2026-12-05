import { isRecord, ptree } from "@oh-my-pi/pi-utils";
import type { Settings } from "../../config/settings";
import { SESSION_SEARCH_LIMIT, type SessionCatalogue, type SessionSearchEntry } from "../../session/session-search";
import { buildSshTarget } from "../../ssh/utils";
import { quotePosixArgv } from "../../utils/shell-quote";
import { cfgDesktopSessionServers } from "./settings-keys";

const MAX_SOURCES = 8;
const MAX_CATALOGUE_BYTES = 512 * 1024;
const SESSION_ID = /^[a-z0-9][a-z0-9_-]{0,127}$/i;
const ALIAS = /^[a-z0-9][a-z0-9._-]{0,127}$/i;
const SESSION_LINK = /^omp:\/\/session\/([a-z0-9][a-z0-9_-]{0,127})(?:\?server=([a-z0-9][a-z0-9._-]{0,127}))?$/i;

export interface SessionLink {
	id: string;
	server?: string;
}

export function isDesktopSessionLink(input: string): boolean {
	return /^omp:\/\/session(?:[/?#]|$)/i.test(input);
}

export function parseDesktopSessionLink(input: string): SessionLink {
	const match = SESSION_LINK.exec(input);
	if (!match || match[0] !== input)
		throw new Error("Invalid session link. Use omp://session/<id> with an optional server alias.");
	return { id: match[1], server: match[2] };
}

function aliases(value: string): string[] {
	return [...new Set(value.split(/[\s,]+/u).filter(Boolean))];
}

export function readDesktopSessionServers(settings: Settings): string[] {
	if (cfgDesktopSessionServers.provenance(settings) !== "global") return [];
	return aliases(cfgDesktopSessionServers.get(settings))
		.filter(alias => ALIAS.test(alias))
		.slice(0, MAX_SOURCES);
}

export async function writeDesktopSessionServers(settings: Settings, value: string): Promise<void> {
	const requested = aliases(value);
	if (requested.length > MAX_SOURCES) throw new Error(`Add at most ${MAX_SOURCES} SSH session servers.`);
	if (requested.some(alias => !ALIAS.test(alias)))
		throw new Error("Enter SSH aliases separated by spaces or commas. Do not include usernames, ports or URLs.");
	cfgDesktopSessionServers.set(settings, requested.join(", "));
	await settings.flush();
	if (readDesktopSessionServers(settings).join(", ") !== requested.join(", ")) {
		throw new Error("Saved to your profile, but the session servers are overridden in this workspace.");
	}
}

export function desktopSessionSsh(alias: string, args: string[]): string[] {
	return [
		"ssh",
		"-T",
		"-a",
		"-x",
		"-o",
		"BatchMode=yes",
		"-o",
		"StrictHostKeyChecking=yes",
		"-o",
		"ConnectTimeout=4",
		"-o",
		"ClearAllForwardings=yes",
		"-o",
		"PermitLocalCommand=no",
		"-o",
		"ServerAliveInterval=10",
		"-o",
		"ServerAliveCountMax=2",
		"--",
		buildSshTarget(undefined, alias),
		quotePosixArgv(["omp", ...args]),
	];
}

function decodeCatalogue(stdout: string): SessionCatalogue {
	const data: unknown = JSON.parse(stdout);
	if (
		!isRecord(data) ||
		data.version !== 1 ||
		typeof data.more !== "boolean" ||
		!Array.isArray(data.sessions) ||
		data.sessions.length > SESSION_SEARCH_LIMIT
	) {
		throw new Error("The remote OMP session catalogue is not compatible.");
	}
	const sessions: SessionSearchEntry[] = [];
	for (const row of data.sessions) {
		if (
			!isRecord(row) ||
			typeof row.id !== "string" ||
			!SESSION_ID.test(row.id) ||
			typeof row.title !== "string" ||
			row.title.length > 512 ||
			typeof row.file !== "string" ||
			!row.file.startsWith("/") ||
			!row.file.endsWith(".jsonl") ||
			row.file.includes("\0") ||
			typeof row.cwd !== "string" ||
			(row.cwd !== "" && !row.cwd.startsWith("/")) ||
			row.cwd.includes("\0")
		) {
			throw new Error("The remote OMP session catalogue returned an invalid session.");
		}
		sessions.push({ id: row.id, title: row.title, cwd: row.cwd, file: row.file });
	}
	return { version: 1, sessions, more: data.more };
}

export async function searchDesktopServer(
	alias: string,
	query: string,
	signal: AbortSignal,
): Promise<SessionCatalogue> {
	const search = AbortSignal.any([signal, AbortSignal.timeout(7_000)]);
	search.throwIfAborted();
	using child = ptree.spawn(desktopSessionSsh(alias, ["session", "list", "--json", "--", query]), { signal: search });
	let remaining = MAX_CATALOGUE_BYTES;
	const response = child.stdout.pipeThrough(
		new TransformStream<Uint8Array, Uint8Array>({
			transform(chunk, controller) {
				remaining -= chunk.byteLength;
				if (remaining < 0) throw new Error("Remote session catalogue exceeds the size limit.");
				controller.enqueue(chunk);
			},
		}),
	);
	const [code, stdout] = await Promise.all([child.exited, new Response(response).text()]);
	if (code !== 0)
		throw new Error(child.peekStderr().trim().split("\n").at(-1) || "Could not reach the OMP session server.");
	return decodeCatalogue(stdout);
}
