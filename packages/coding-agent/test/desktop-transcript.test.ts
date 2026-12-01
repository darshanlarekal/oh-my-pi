import { describe, expect, it } from "bun:test";
import type { AgentMessage } from "@oh-my-pi/pi-agent-core";
import type { DesktopRow } from "../src/modes/desktop/binding";
import { DesktopTranscript } from "../src/modes/desktop/transcript";

function sink() {
	const rows: DesktopRow[] = [];
	return {
		rows,
		sink: {
			setRows: (next: DesktopRow[]) => {
				rows.splice(0, rows.length, ...next);
			},
			setRow: (index: number, row: DesktopRow) => {
				if (index < rows.length) rows[index] = row;
				else if (index === rows.length) rows.push(row);
			},
		},
	};
}

function user(text: string): AgentMessage {
	return { role: "user", content: text, timestamp: 0 } as AgentMessage;
}

describe("DesktopTranscript", () => {
	it("keeps parallel tool calls in their own rows when results finish out of order", () => {
		const fake = sink();
		const transcript = new DesktopTranscript(fake.sink);
		transcript.handle({ type: "tool_execution_start", toolCallId: "a", toolName: "read", args: { path: "a.ts" } });
		transcript.handle({ type: "tool_execution_start", toolCallId: "b", toolName: "read", args: { path: "b.ts" } });
		transcript.handle({
			type: "tool_execution_end",
			toolCallId: "b",
			toolName: "read",
			result: { content: [{ type: "text", text: "B" }] },
			isError: false,
		});
		transcript.handle({
			type: "tool_execution_end",
			toolCallId: "a",
			toolName: "read",
			result: { content: [{ type: "text", text: "A" }] },
			isError: false,
		});
		expect(fake.rows).toHaveLength(2);
		expect(fake.rows[0]?.text).toContain("A");
		expect(fake.rows[1]?.text).toContain("B");
		expect(fake.rows[0]?.kind).toBe("toolResult");
		expect(fake.rows[1]?.kind).toBe("toolResult");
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
