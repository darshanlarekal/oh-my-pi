import { afterEach, describe, expect, it } from "bun:test";
import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import type { AgentSession, SessionStats } from "../src/session/agent-session";
import type { SessionEntry } from "../src/session/session-entries";
import { SessionManager } from "../src/session/session-manager";
import type { DesktopAction, DesktopContextPage } from "../src/modes/desktop/binding";
import {
	DESKTOP_CONTEXT_BODY_LIMIT,
	DESKTOP_CONTEXT_PAGE_SIZE,
	exportDesktopContext,
	readDesktopContextBody,
	readDesktopContextPage,
	readDesktopContextUsage,
} from "../src/modes/desktop/context";

const roots: string[] = [];

async function tempRoot(label: string): Promise<string> {
	const root = await fs.mkdtemp(path.join(os.tmpdir(), `omp-context-${label}-`));
	roots.push(root);
	return root;
}

afterEach(async () => {
	for (const root of roots.splice(0)) await fs.rm(root, { recursive: true, force: true });
});

function action(value: string, requestId = "req"): DesktopAction {
	return { kind: "context-view", value, answers: { requestId } };
}

function messageEntry(id: string, role: string, timestamp: string, content = "hello"): SessionEntry {
	return {
		type: "message",
		id,
		parentId: null,
		timestamp,
		message: { role, content, timestamp: Date.parse(timestamp) },
	} as unknown as SessionEntry;
}

function fakeManager(entries: SessionEntry[], name: string | undefined = "Desktop context test"): SessionManager {
	return {
		getBranchView: () => entries,
		getEntries: () => entries,
		getEntriesView: () => entries,
		getSessionName: () => name,
		getSessionId: () => "session-1",
		getHeader: () => ({ type: "session", id: "session-1", timestamp: "2026-12-02T10:00:00.000Z", cwd: "/tmp" }),
	} as unknown as SessionManager;
}

function stats(reasoning = 0): SessionStats {
	return {
		sessionFile: "/tmp/session.jsonl",
		sessionId: "session-1",
		userMessages: 7,
		assistantMessages: 5,
		toolCalls: 3,
		toolResults: 3,
		totalMessages: 15,
		tokens: {
			input: 1200,
			output: 345,
			reasoning,
			cacheRead: 678,
			cacheWrite: 90,
			total: 2313,
		},
		premiumRequests: 0,
		cost: 0,
	};
}

function sessionWith(entries: SessionEntry[], usage = { tokens: 1234, contextWindow: 200_000 }): AgentSession {
	return {
		model: { id: "claude-sonnet-4", provider: "anthropic", name: "Claude Sonnet 4" },
		sessionManager: fakeManager(entries),
		getContextUsage: () => ({ ...usage, percent: 0 }),
		getSessionStats: () => stats(),
	} as unknown as AgentSession;
}

function fieldMap(page: DesktopContextPage): Record<string, string> {
	return Object.fromEntries(page.fields.map(field => [field.id, field.value]));
}

const ENTRIES: SessionEntry[] = Array.from({ length: 130 }, (_, index) =>
	messageEntry(
		`entry-${index}`,
		index % 2 === 0 ? "user" : "assistant",
		new Date(Date.UTC(2026, 11, 2, 10, 0, index)).toISOString(),
		`message ${index}`,
	),
);
ENTRIES.push({
	type: "model_change",
	id: "model-change",
	parentId: "entry-129",
	timestamp: "2026-12-02T10:03:00.000Z",
} as unknown as SessionEntry);

describe("desktop context usage", () => {
	it("reports the current tokens and leaves an unknown window absent", () => {
		const full = sessionWith([], { tokens: 1234, contextWindow: 200_000 });
		expect(readDesktopContextUsage(full)).toEqual({ used: 1234, limit: 200_000 });
		const noWindow = sessionWith([], { tokens: 12, contextWindow: 0 });
		expect(readDesktopContextUsage(noWindow)).toEqual({ used: 12 });
	});

	it("rounds provider numbers instead of faking a window", () => {
		const session = {
			getContextUsage: () => ({ tokens: 123.7, contextWindow: Number.NaN, percent: 0 }),
		} as unknown as AgentSession;
		expect(readDesktopContextUsage(session)).toEqual({ used: 124 });
	});
});

describe("desktop context page", () => {
	it("pages the active branch in order and returns actual entry timestamps", () => {
		const session = sessionWith(ENTRIES);
		const first = readDesktopContextPage(session, action("", "page-1"));
		expect(first.requestId).toBe("page-1");
		expect(first.error).toBe("");
		expect(first.messages).toHaveLength(DESKTOP_CONTEXT_PAGE_SIZE);
		const messageTime = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });
		expect(first.messages[0]).toEqual({
			id: "entry-0",
			role: "user",
			time: messageTime.format(new Date((ENTRIES[0] as { message: { timestamp: number } }).message.timestamp)),
		});
		expect(first.messages.at(-1)?.id).toBe(`entry-${DESKTOP_CONTEXT_PAGE_SIZE - 1}`);
		expect(first.nextCursor).toBeTruthy();

		const second = readDesktopContextPage(session, action(first.nextCursor, "page-2"));
		expect(second.requestId).toBe("page-2");
		expect(second.messages[0].id).toBe("entry-64");

		const third = readDesktopContextPage(session, action(second.nextCursor, "page-3"));
		expect(third.messages.map(message => message.id)).toEqual(["entry-128", "entry-129", "model-change"]);
		expect(third.messages.at(-1)?.role).toBe("model_change");
		expect(third.nextCursor).toBe("");
	});

	it("restarts pagination if a rewind replaced the loaded prefix", () => {
		const branch = [...ENTRIES];
		const session = sessionWith(branch);
		const first = readDesktopContextPage(session, action(""));
		const timestamp = branch[0].timestamp;
		branch.splice(8, branch.length - 8, messageEntry("new-entry", "user", timestamp));

		for (const summaryOnly of ["false", "true"]) {
			const next = action(first.nextCursor);
			next.answers.summaryOnly = summaryOnly;
			const response = readDesktopContextPage(session, next);
			expect(response.error).toBe("");
			expect(response.reset).toBe(true);
			expect(response.messages.map(message => message.id)).toEqual(branch.map(entry => entry.id));
			expect(response.nextCursor).toBe("");
		}
	});

	it("refreshes stats without paging ahead, or appends when the displayed tail grows", () => {
		const branch = ENTRIES.slice(0, DESKTOP_CONTEXT_PAGE_SIZE + 1);
		const session = sessionWith(branch);
		const first = readDesktopContextPage(session, action(""));
		const refresh = action(first.nextCursor);
		refresh.answers.summaryOnly = "true";
		const summary = readDesktopContextPage(session, refresh);
		expect(summary.messages).toEqual([]);
		expect(summary.nextCursor).toBe(first.nextCursor);

		const newest = messageEntry("newest", "user", branch[0].timestamp);
		const tail = `${branch.length}:${branch.at(-1)!.id}`;
		branch.push(newest);
		const response = readDesktopContextPage(session, action(tail));
		expect(response.reset).toBe(false);
		expect(response.messages.map(message => message.id)).toEqual([newest.id]);
	});

	it("uses the message timestamp rather than the branch record insertion time", () => {
		const entry = messageEntry("entry-time", "user", "2026-12-02T12:00:00.000Z", "hello");
		(entry as { message: { timestamp: number } }).message.timestamp = Date.parse("2026-12-02T10:00:00.000Z");
		const session = sessionWith([entry]);
		const page = readDesktopContextPage(session, action(""));
		const expected = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" }).format(
			new Date("2026-12-02T10:00:00.000Z"),
		);
		expect(page.messages[0].time).toBe(expected);
	});

	it("reports provider, model, context and recorded token totals with real counts", () => {
		const fields = fieldMap(readDesktopContextPage(sessionWith(ENTRIES), action("")));
		expect(fields).toMatchObject({
			Model: "Claude Sonnet 4",
			Provider: "Anthropic",
			Session: "Desktop context test",
			"Raw entries": "131",
			Messages: "15",
			"User messages": "7",
			"Assistant messages": "5",
			"Tool calls": "3",
			"Tool results": "3",
			"Context used": "1,234",
			"Context limit": "200,000",
			Input: "1,200",
			Output: "345",
			"Cache read": "678",
			"Cache write": "90",
			"Total tokens": "2,313",
		});
		const format = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });
		expect(fields["Session Created"]).toBe(format.format(new Date("2026-12-02T10:00:00.000Z")));
		expect(fields["Last Activity"]).toBe(format.format(new Date(ENTRIES.at(-1)!.timestamp)));
		expect(fields.Reasoning).toBeUndefined();
	});

	it("falls back to the session id when the session has no friendly name", () => {
		const session = {
			...sessionWith([]),
			sessionManager: fakeManager([], ""),
		} as unknown as AgentSession;
		expect(fieldMap(readDesktopContextPage(session, action(""))).Session).toBe("session-1");
	});

	it("includes reasoning only when the provider reported a separate count", () => {
		const session = {
			...sessionWith(ENTRIES),
			getSessionStats: () => stats(42),
		} as unknown as AgentSession;
		expect(fieldMap(readDesktopContextPage(session, action(""))).Reasoning).toBe("42");
	});

	it("refuses a cursor that has no entry anchor", () => {
		const page = readDesktopContextPage(sessionWith(ENTRIES), action("64"));
		expect(page.requestId).toBe("req");
		expect(page.messages).toEqual([]);
		expect(page.error).toContain("cursor");
	});
});

describe("desktop context entry body", () => {
	it("returns the selected entry's raw record on the active branch", () => {
		const session = sessionWith(ENTRIES);
		const body = readDesktopContextBody(session, { ...action("entry-0"), kind: "context-body" });
		expect(body.requestId).toBe("req");
		expect(body.error).toBe("");
		expect(body.id).toBe("entry-0");
		expect(body.text).toContain('"role": "user"');
		expect(body.text).toContain('"message 0"');
	});

	it("rejects an entry that is not on the active branch", () => {
		const session = sessionWith([ENTRIES[0]]);
		const body = readDesktopContextBody(session, { ...action("entry-1"), kind: "context-body" });
		expect(body.error).toContain("active session branch");
		expect(body.text).toBe("");
	});

	it("bounds a large entry and marks the preview as truncated", () => {
		const long = messageEntry("long", "user", "2026-12-02T10:00:00.000Z", "x".repeat(40_000));
		const body = readDesktopContextBody(sessionWith([long]), { ...action("long"), kind: "context-body" });
		expect(body.error).toBe("");
		expect(body.text).toContain("preview truncated");
		expect(body.text.length).toBeLessThan(DESKTOP_CONTEXT_BODY_LIMIT + 100);
	});
});

describe("desktop context export", () => {
	it("writes the current header and active branch entries as JSONL", async () => {
		const root = await tempRoot("export");
		const manager = SessionManager.create(root, path.join(root, "sessions"));
		const first = manager.appendMessage({ role: "user", content: "first", timestamp: 1 });
		manager.appendMessage({ role: "user", content: "second", timestamp: 2 });
		await manager.ensureOnDisk();
		// Keep an off-branch entry: the export follows the active branch, not the whole tree.
		manager.branch(first);
		manager.appendMessage({ role: "user", content: "branch", timestamp: 3 });
		const destination = path.join(root, "session-export.jsonl");
		const exported = await exportDesktopContext({ sessionManager: manager }, destination, false);
		expect(exported).toBe(destination);
		const lines = (await fs.readFile(exported, "utf8"))
			.trimEnd()
			.split("\n")
			.map(line => JSON.parse(line));
		expect(lines[0]).toMatchObject({ type: "session", id: manager.getSessionId() });
		expect(lines.slice(1).map(record => record.id)).toEqual(manager.getBranch().map(entry => entry.id));
		expect(lines).toHaveLength(manager.getBranch().length + 1);
		expect(manager.getEntries().length).toBeGreaterThan(manager.getBranch().length);

		await expect(exportDesktopContext({ sessionManager: manager }, destination, false)).rejects.toThrow(
			"already exists",
		);
		await expect(exportDesktopContext({ sessionManager: manager }, destination, true)).resolves.toBe(destination);
	});

	it("adds the jsonl extension and keeps the fallback from overwriting", async () => {
		const root = await tempRoot("fallback");
		const manager = SessionManager.create(root, path.join(root, "sessions"));
		manager.appendMessage({ role: "user", content: "export me", timestamp: 1 });
		await manager.ensureOnDisk();
		const requested = path.join(root, "raw-session");
		const exported = await exportDesktopContext({ sessionManager: manager }, requested, false);
		expect(exported).toBe(`${requested}.jsonl`);
		await expect(exportDesktopContext({ sessionManager: manager }, requested, false)).rejects.toThrow(
			"already exists",
		);
	});

	it("requires an absolute destination and an on-disk session header", async () => {
		const manager = SessionManager.inMemory();
		await expect(exportDesktopContext({ sessionManager: manager }, "relative.jsonl", false)).rejects.toThrow(
			"absolute path",
		);
		const root = await tempRoot("missing-header");
		const unsaved = {
			sessionManager: { getHeader: () => null, getEntries: () => [] } as unknown as SessionManager,
		};
		await expect(exportDesktopContext(unsaved, path.join(root, "session.jsonl"), false)).rejects.toThrow(
			"Save this session",
		);
	});
});
