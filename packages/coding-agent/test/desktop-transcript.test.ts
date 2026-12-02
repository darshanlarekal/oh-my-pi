import { describe, expect, it, vi } from "bun:test";
import type { AgentMessage } from "@oh-my-pi/pi-agent-core";
import type { AssistantMessage } from "@oh-my-pi/pi-ai";
import type { DesktopRow } from "../src/modes/desktop/binding";
import { DesktopTranscript } from "../src/modes/desktop/transcript";
import { assistantMsg } from "./utilities";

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

function user(text: string): AgentMessage {
	return { role: "user", content: text, timestamp: 0 } as AgentMessage;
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
		const message = (text: string) =>
			({ role: "assistant", content: [{ type: "text", text }], timestamp: 0 }) as AgentMessage;
		transcript.handle({ type: "message_start", message: message("a") });
		transcript.handle({ type: "message_update", message: message("ab"), assistantMessageEvent: {} as never });
		transcript.handle({ type: "message_end", message: message("abc") });
		expect(fake.rows).toHaveLength(1);
		expect(fake.rows[0]?.text).toBe("abc");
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
});
