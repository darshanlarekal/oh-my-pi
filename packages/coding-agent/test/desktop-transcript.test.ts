import { afterEach, describe, expect, it, vi } from "bun:test";
import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import type { AgentMessage } from "@oh-my-pi/pi-agent-core";
import type { AssistantMessage, UserMessage } from "@oh-my-pi/pi-ai";
import { COLLAB_PROMPT_MESSAGE_TYPE } from "@oh-my-pi/pi-wire";
import type { DesktopRow } from "../src/modes/desktop/binding";
import { DesktopTranscript } from "../src/modes/desktop/transcript";
import { SKILL_PROMPT_MESSAGE_TYPE } from "../src/session/messages";
import { SessionManager } from "../src/session/session-manager";
import { assistantMsg } from "./utilities";

const roots: string[] = [];

afterEach(async () => {
	for (const root of roots.splice(0)) await fs.rm(root, { recursive: true, force: true });
});

/** Save a conversation with a real compaction entry, then reopen it from disk. */
async function reopenedCompactedSession(): Promise<SessionManager> {
	const root = await fs.mkdtemp(path.join(os.tmpdir(), "omp-desktop-transcript-"));
	roots.push(root);
	const manager = SessionManager.create(root, path.join(root, "sessions"));
	manager.appendMessage(user("old question"));
	manager.appendMessage(assistantMsg("old answer"));
	const kept = manager.appendMessage(user("recent question"));
	manager.appendMessage(assistantMsg("recent answer"));
	manager.appendCompaction("Earlier turns summarized", undefined, kept, 1_000, { tokensAfter: 20 });
	await manager.ensureOnDisk();
	const file = manager.getSessionFile();
	if (!file) throw new Error("Expected a saved session file");
	return SessionManager.open(file);
}

function messageText(message: AgentMessage): string {
	if (!("content" in message)) return "";
	if (typeof message.content === "string") return message.content;
	return message.content.flatMap(part => (part.type === "text" ? [part.text] : [])).join("\n");
}

function conversation(messages: readonly AgentMessage[]): string[] {
	return messages.filter(message => message.role === "user" || message.role === "assistant").map(messageText);
}

function sink() {
	const rows: DesktopRow[] = [];
	return {
		rows,
		sink: {
			setRows: (next: DesktopRow[]) => {
				rows.splice(0, rows.length, ...next.map(row => ({ ...row })));
			},
			setRow: (index: number, row: DesktopRow) => {
				if (index < rows.length) rows[index] = { ...row };
				else if (index === rows.length) rows.push({ ...row });
			},
		},
	};
}

function user(text: string): UserMessage {
	return { role: "user", content: text, timestamp: 0 };
}

describe("DesktopTranscript", () => {
	it("keeps tool disclosures attached to the original calls before and after hydration", () => {
		const fake = sink();
		const transcript = new DesktopTranscript(fake.sink);
		const calls: AssistantMessage = {
			...assistantMsg(""),
			content: [
				{ type: "toolCall", id: "a", name: "read", arguments: { path: "a.ts" } },
				{ type: "toolCall", id: "b", name: "read", arguments: { path: "b.ts" } },
			],
		};
		transcript.handle({ type: "message_end", message: calls });
		transcript.handle({ type: "tool_execution_start", toolCallId: "b", toolName: "read", args: { path: "b.ts" } });
		transcript.handle({ type: "tool_execution_start", toolCallId: "a", toolName: "read", args: { path: "a.ts" } });
		const resultB = { content: [{ type: "text" as const, text: "missing file" }] };
		const resultA = { content: [{ type: "text" as const, text: "contents" }] };
		transcript.handle({
			type: "tool_execution_end",
			toolCallId: "b",
			toolName: "read",
			result: resultB,
			isError: true,
		});
		transcript.handle({
			type: "tool_execution_end",
			toolCallId: "a",
			toolName: "read",
			result: resultA,
			isError: false,
		});
		const expected = [
			{ id: "a", kind: "toolResult", label: "read", summary: "a.ts", text: "contents" },
			{ id: "b", kind: "toolError", label: "read", summary: "b.ts", text: "missing file" },
		];
		expect(fake.rows).toEqual(expected);
		transcript.hydrate([
			calls,
			{ role: "toolResult", toolCallId: "b", toolName: "read", ...resultB, isError: true } as AgentMessage,
			{ role: "toolResult", toolCallId: "a", toolName: "read", ...resultA, isError: false } as AgentMessage,
		]);
		expect(fake.rows).toEqual(expected);
	});

	it("publishes partial output for both tool rows in the same flush window", () => {
		const fake = sink();
		const transcript = new DesktopTranscript(fake.sink);
		vi.useFakeTimers();
		try {
			for (const id of ["a", "b"]) {
				const args = { path: `${id}.ts` };
				transcript.handle({ type: "tool_execution_start", toolCallId: id, toolName: "read", args });
				transcript.handle({
					type: "tool_execution_update",
					toolCallId: id,
					toolName: "read",
					args,
					partialResult: { content: [{ type: "text", text: `${id} output` }] },
				});
			}
			vi.advanceTimersByTime(100);
			expect(fake.rows).toEqual([
				{ id: "a", kind: "tool", label: "read", summary: "a.ts", text: "a output" },
				{ id: "b", kind: "tool", label: "read", summary: "b.ts", text: "b output" },
			]);
		} finally {
			transcript.close();
			vi.useRealTimers();
		}
	});

	it("does not duplicate a submitted prompt when the session echoes it", () => {
		const fake = sink();
		const transcript = new DesktopTranscript(fake.sink);
		transcript.addUser("hello");
		transcript.handle({ type: "message_start", message: user("hello") });
		expect(fake.rows.filter(row => row.kind === "user")).toHaveLength(1);
	});

	it("streams assistant text into one row", () => {
		const fake = sink();
		const transcript = new DesktopTranscript(fake.sink);
		const message = (text: string): AssistantMessage => ({
			...assistantMsg(text),
			content: text ? [{ type: "text", text }] : [],
		});
		vi.useFakeTimers();
		try {
			transcript.handle({ type: "message_start", message: message("a") });
			transcript.handle({ type: "message_update", message: message("ab"), assistantMessageEvent: {} as never });
			vi.advanceTimersByTime(40);
			expect(fake.rows).toMatchObject([{ text: "ab" }]);
			transcript.handle({ type: "message_update", message: message("abc"), assistantMessageEvent: {} as never });
			transcript.handle({ type: "message_end", message: { ...message(""), stopReason: "aborted" } });
			vi.advanceTimersByTime(40);
			expect(fake.rows).toMatchObject([{ kind: "assistant", text: "abc" }, { kind: "error" }]);
		} finally {
			transcript.close();
			vi.useRealTimers();
		}
	});

	it("summarizes a long persisted transcript instead of drawing every row", () => {
		const fake = sink();
		const transcript = new DesktopTranscript(fake.sink);
		const messages = Array.from({ length: 300 }, (_, index) => user(`message ${index}`));
		transcript.hydrate(messages);
		expect(fake.rows).toHaveLength(251);
		expect(fake.rows[0]?.kind).toBe("notice");
		expect(fake.rows.at(-1)?.text).toBe("message 299");
	});

	it("reconciles the visible history after the session removes earlier messages", () => {
		const fake = sink();
		const transcript = new DesktopTranscript(fake.sink);
		const kept = [user("new question"), assistantMsg("new answer")];
		transcript.hydrate([user("old question"), assistantMsg("old answer"), ...kept]);
		transcript.reconcile(kept);
		expect(fake.rows.map(row => row.text)).toEqual(["new question", "new answer"]);
	});

	it("keeps saved turns visible when a compacted session is reopened", async () => {
		const manager = await reopenedCompactedSession();
		const model = manager.buildSessionContext().messages;
		const saved = manager.buildSessionContext({ transcript: true, includeMessageEntryIds: true });
		// The fixture is genuinely compacted: the model input lost the turns before the boundary.
		expect(conversation(model)).toEqual(["recent question", "recent answer"]);
		const fake = sink();
		const transcript = new DesktopTranscript(fake.sink);
		transcript.hydrate(saved.messages, saved.messageEntryIds);
		expect(fake.rows.map(row => row.text)).toEqual([
			"old question",
			"old answer",
			"recent question",
			"recent answer",
		]);
		const old = transcript.promptHistory().find(prompt => prompt.label === "old question");
		expect(old?.id).toBe(manager.getBranchView().find(entry => entry.type === "message")?.id);
		expect(transcript.revealPrompt(old!.id)).toBe(fake.rows[0]?.id);
	});

	it("reveals the chosen instance of a duplicated prompt outside the live window without disrupting streaming", () => {
		const fake = sink();
		const transcript = new DesktopTranscript(fake.sink);
		const messages = Array.from({ length: 280 }, (_, index) =>
			user(index % 260 === 5 ? "same prompt" : `prompt ${index}`),
		);
		const ids = messages.map((_, index) => `entry-${index}`);
		transcript.hydrate(messages, ids);
		expect(fake.rows.some(row => row.id === "prompt:entry-5")).toBe(false);
		expect(
			transcript
				.promptHistory()
				.filter(prompt => prompt.label === "same prompt")
				.map(prompt => prompt.id),
		).toEqual(["entry-265", "entry-5"]);
		transcript.handle({ type: "message_start", message: assistantMsg("streaming") });
		expect(transcript.revealPrompt("entry-5")).toBe("prompt:entry-5");
		expect(fake.rows[1]).toMatchObject({ text: "same prompt", id: "prompt:entry-5" });
		transcript.handle({ type: "message_end", message: assistantMsg("stream finished") });
		expect(fake.rows.at(-1)).toMatchObject({ kind: "assistant", text: "stream finished" });
		transcript.reconcile([...messages, assistantMsg("persisted answer")], [...ids, "answer"]);
		expect(fake.rows.at(-1)).toMatchObject({ text: "persisted answer", id: "reply:answer" });
		expect(fake.rows[1]?.id).toBe("prompt:entry-5");
		expect(transcript.revealPrompt("missing")).toBeUndefined();
	});

	it("shows an image-only prompt instead of a blank bubble", () => {
		const message = {
			role: "user",
			content: [{ type: "image", data: "aGVsbG8=", mimeType: "image/png" }],
			timestamp: 0,
		} as AgentMessage;
		const hydrated = sink();
		new DesktopTranscript(hydrated.sink).hydrate([message]);
		expect(hydrated.rows).toEqual([{ kind: "user", label: "You", text: "[Image]" }]);
		const live = sink();
		new DesktopTranscript(live.sink).handle({ type: "message_start", message });
		expect(live.rows).toEqual([{ kind: "user", label: "You", text: "[Image]" }]);
	});

	it("shows a user-invoked skill prompt as its draft, not the expanded skill body", () => {
		const skillPrompt = {
			role: "custom",
			customType: SKILL_PROMPT_MESSAGE_TYPE,
			content: "expanded skill instructions that are not the prompt",
			display: true,
			details: {
				name: "disk-cleanup",
				path: "/skills/disk-cleanup/SKILL.md",
				args: "now",
				prompt: "please /skill:disk-cleanup now",
				lineCount: 3,
			},
			attribution: "user",
			timestamp: 0,
		} as AgentMessage;
		const hydrated = sink();
		new DesktopTranscript(hydrated.sink).hydrate([skillPrompt]);
		expect(hydrated.rows).toEqual([{ kind: "user", label: "You", text: "please /skill:disk-cleanup now" }]);
		const live = sink();
		new DesktopTranscript(live.sink).handle({ type: "message_start", message: skillPrompt });
		expect(live.rows).toEqual([{ kind: "user", label: "You", text: "please /skill:disk-cleanup now" }]);
		const legacy = sink();
		new DesktopTranscript(legacy.sink).hydrate([{ ...skillPrompt, details: undefined } as AgentMessage]);
		expect(legacy.rows).toEqual([{ kind: "user", label: "You", text: "[Skill]" }]);
		const injected = sink();
		new DesktopTranscript(injected.sink).hydrate([{ ...skillPrompt, attribution: "agent" } as AgentMessage]);
		expect(injected.rows).toEqual([]);
	});

	it("labels a writable collab prompt by its sender", () => {
		const message = {
			role: "custom",
			customType: COLLAB_PROMPT_MESSAGE_TYPE,
			content: "hello from the paired device",
			display: true,
			details: { from: "Alice" },
			attribution: "user",
			timestamp: 0,
		} as AgentMessage;
		const hydrated = sink();
		new DesktopTranscript(hydrated.sink).hydrate([message]);
		expect(hydrated.rows).toEqual([{ kind: "user", label: "Alice (remote)", text: "hello from the paired device" }]);
		const live = sink();
		new DesktopTranscript(live.sink).handle({ type: "message_start", message });
		expect(live.rows).toEqual([{ kind: "user", label: "Alice (remote)", text: "hello from the paired device" }]);
	});
});
