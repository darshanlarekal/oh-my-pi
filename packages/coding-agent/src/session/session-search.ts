import { isEmptySession, listAllSessions, sessionDisplayName } from "./session-listing";

export const SESSION_SEARCH_LIMIT = 16;

export interface SessionSearchEntry {
	id: string;
	file: string;
	cwd: string;
	title: string;
}

export interface SessionCatalogue {
	version: 1;
	sessions: SessionSearchEntry[];
	more: boolean;
}

/** The shared title/project search contract. An exact ID is always included, even for an empty chat. */
export async function searchSavedSessions(query: string): Promise<SessionCatalogue> {
	const needle = query.trim().toLowerCase();
	const terms = needle.split(/\s+/u);
	const exact: SessionSearchEntry[] = [];
	const matches: SessionSearchEntry[] = [];
	for (const session of await listAllSessions()) {
		const id = session.id.toLowerCase();
		const exactId = id === needle;
		if (!exactId && (matches.length > SESSION_SEARCH_LIMIT || isEmptySession(session))) continue;
		const title = sessionDisplayName(session);
		const text = `${id}\n${title}\n${session.cwd}`.toLowerCase();
		if (!exactId && !terms.every(term => text.includes(term))) continue;
		(exactId ? exact : matches).push({
			id: session.id,
			file: session.path,
			cwd: session.cwd,
			title: title.slice(0, 512),
		});
	}
	const rows = [...exact, ...matches];
	return { version: 1, sessions: rows.slice(0, SESSION_SEARCH_LIMIT), more: rows.length > SESSION_SEARCH_LIMIT };
}
