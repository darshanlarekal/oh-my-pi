/**
 * Transcript projection: turns agent messages and live tool events into the
 * flat rows the native window draws. Tool rows are keyed by call id, so
 * parallel calls complete into their own row. Streaming text updates the last
 * assistant row at a bounded rate.
 */
import type { AgentMessage } from "@oh-my-pi/pi-agent-core";
import type { AgentSessionEvent } from "../../session/agent-session-events";
import type { DesktopRow } from "./binding";

const STREAM_FLUSH_MS = 40;
const TOOL_TEXT_LIMIT = 2_000;
/** Rows kept when a long persisted session is opened; older rows are summarized. */
const MAX_ROWS = 250;
/** Argument keys worth showing before the raw JSON. */
const INTERESTING_ARGS: Record<string, true> = {
	command: true,
	path: true,
	file_path: true,
	filePath: true,
	pattern: true,
	query: true,
	url: true,
};

export interface RowSink {
	setRows(rows: DesktopRow[]): void;
	setRow(index: number, row: DesktopRow): void;
}

interface StreamingRow {
	index: number;
}

/** One row per visible message or tool call. */
export class DesktopTranscript {
	#sink: RowSink;
	#rows: DesktopRow[] = [];
	#toolRows = new Map<string, number>();
	#toolArgs = new Map<string, string>();
	#stream: StreamingRow | undefined;
	#flushTimer: ReturnType<typeof setTimeout> | undefined;
	#closed = false;

	constructor(sink: RowSink) {
		this.#sink = sink;
	}

	hydrate(messages: readonly AgentMessage[]): void {
		if (this.#flushTimer !== undefined) {
			clearTimeout(this.#flushTimer);
			this.#flushTimer = undefined;
		}
		this.#rows = capRows(rowsFromMessages(messages));
		this.#stream = undefined;
		this.#toolRows.clear();
		this.#toolArgs.clear();
		this.#sink.setRows(this.#rows);
	}

	/** Show a submitted prompt before the provider stream starts. */
	addUser(text: string): void {
		this.#append({ kind: "user", label: "You", text });
	}

	handle(event: AgentSessionEvent): void {
		switch (event.type) {
			case "message_start":
				this.#messageStart(event.message);
				break;
			case "message_update":
				this.#messageUpdate(event.message);
				break;
			case "message_end":
				this.#messageEnd(event.message);
				break;
			case "tool_execution_start":
				this.#toolStart(event.toolCallId, event.toolName, event.args);
				break;
			case "tool_execution_update":
				this.#toolUpdate(event.toolCallId, event.partialResult);
				break;
			case "tool_execution_end":
				this.#toolEnd(event.toolCallId, event.toolName, event.result, event.isError === true);
				break;
			default:
				break;
		}
	}

	close(): void {
		this.#closed = true;
		if (this.#flushTimer !== undefined) {
			clearTimeout(this.#flushTimer);
			this.#flushTimer = undefined;
		}
	}

	#messageStart(message: AgentMessage): void {
		if (message.role === "user") {
			const text = messageText(message);
			const last = this.#rows[this.#rows.length - 1];
			// The host already shows a submitted prompt; the session's echo is not a
			// second message.
			if (!last || last.kind !== "user" || last.text !== text) {
				this.#append({ kind: "user", label: "You", text });
			}
			return;
		}
		if (message.role === "assistant") {
			const text = messageText(message);
			if (text.length === 0) return;
			const index = this.#rows.length;
			this.#rows.push({ kind: "assistant", label: "Assistant", text });
			this.#stream = { index };
			this.#sink.setRow(index, this.#rows[index]!);
		}
	}

	#messageUpdate(message: AgentMessage): void {
		if (message.role !== "assistant") return;
		const row = this.#stream;
		const text = messageText(message);
		if (!row) {
			if (text.length === 0) return;
			const index = this.#rows.length;
			this.#rows.push({ kind: "assistant", label: "Assistant", text });
			this.#stream = { index };
			this.#scheduleFlush(index);
			return;
		}
		const current = this.#rows[row.index];
		if (!current) return;
		current.text = text;
		this.#scheduleFlush(row.index);
	}

	#messageEnd(message: AgentMessage): void {
		if (message.role !== "assistant") return;
		const row = this.#stream;
		if (!row) return;
		const current = this.#rows[row.index];
		if (current) {
			current.text = messageText(message) || current.text;
			this.#sink.setRow(row.index, current);
		}
		this.#stream = undefined;
	}

	#toolStart(id: string, name: string, args: unknown): void {
		const index = this.#rows.length;
		const summary = summarizeArgs(args);
		this.#toolRows.set(id, index);
		this.#toolArgs.set(id, summary);
		this.#rows.push({ kind: "tool", label: name, text: summary });
		this.#sink.setRow(index, this.#rows[index]!);
	}

	#toolUpdate(id: string, partial: unknown): void {
		const index = this.#toolRows.get(id);
		if (index === undefined) return;
		const row = this.#rows[index];
		if (!row) return;
		row.text = joinParts(this.#toolArgs.get(id) ?? "", summarizeResult(partial));
		this.#scheduleFlush(index);
	}

	#toolEnd(id: string, name: string, result: unknown, isError: boolean): void {
		const index = this.#toolRows.get(id);
		const row = index === undefined ? undefined : this.#rows[index];
		if (index === undefined || !row) return;
		row.kind = isError ? "error" : "toolResult";
		row.label = isError ? `${name} failed` : name;
		row.text = joinParts(this.#toolArgs.get(id) ?? "", summarizeResult(result));
		this.#toolArgs.delete(id);
		this.#toolRows.delete(id);
		this.#sink.setRow(index, row);
	}

	#append(row: DesktopRow): void {
		const index = this.#rows.length;
		this.#rows.push(row);
		this.#sink.setRow(index, row);
	}

	#scheduleFlush(index: number): void {
		if (this.#closed || this.#flushTimer !== undefined) return;
		this.#flushTimer = setTimeout(() => {
			this.#flushTimer = undefined;
			const row = this.#rows[index];
			if (row) this.#sink.setRow(index, row);
		}, STREAM_FLUSH_MS);
	}
}

function rowsFromMessages(messages: readonly AgentMessage[]): DesktopRow[] {
	const rows: DesktopRow[] = [];
	const toolRows = new Map<string, number>();
	for (const message of messages) {
		if (message.role === "user") {
			rows.push({ kind: "user", label: "You", text: messageText(message) });
			continue;
		}
		if (message.role === "assistant") {
			const text = messageText(message);
			if (text.length > 0) rows.push({ kind: "assistant", label: "Assistant", text });
			for (const call of toolCalls(message)) {
				toolRows.set(call.id, rows.length);
				rows.push({ kind: "tool", label: call.name, text: summarizeArgs(call.arguments) });
			}
			continue;
		}
		if (message.role === "toolResult") {
			const index = toolRows.get(message.toolCallId);
			const row = index === undefined ? undefined : rows[index];
			if (index === undefined || !row) continue;
			row.kind = message.isError ? "error" : "toolResult";
			row.label = message.isError ? `${message.toolName} failed` : message.toolName;
			row.text = joinParts(row.text, summarizeResult(message));
		}
	}
	return rows;
}

function capRows(rows: DesktopRow[]): DesktopRow[] {
	if (rows.length <= MAX_ROWS) return rows;
	const hidden = rows.length - MAX_ROWS;
	return [{ kind: "notice", label: "History", text: `${hidden} earlier rows are hidden.` }, ...rows.slice(-MAX_ROWS)];
}

function toolCalls(message: AgentMessage): Array<{ id: string; name: string; arguments: unknown }> {
	const content: unknown = "content" in message ? message.content : undefined;
	if (!Array.isArray(content)) return [];
	const calls: Array<{ id: string; name: string; arguments: unknown }> = [];
	for (const block of content) {
		if (typeof block !== "object" || block === null) continue;
		if (!("type" in block) || block.type !== "toolCall") continue;
		if (!("id" in block) || typeof block.id !== "string") continue;
		if (!("name" in block) || typeof block.name !== "string") continue;
		calls.push({ id: block.id, name: block.name, arguments: "arguments" in block ? block.arguments : undefined });
	}
	return calls;
}

function messageText(message: AgentMessage): string {
	const content: unknown = "content" in message ? message.content : undefined;
	if (typeof content === "string") return content;
	if (!Array.isArray(content)) return "";
	const parts: string[] = [];
	for (const block of content) {
		if (typeof block !== "object" || block === null) continue;
		if (!("type" in block) || block.type !== "text") continue;
		if ("text" in block && typeof block.text === "string") parts.push(block.text);
	}
	return parts.join("\n").trim();
}

function summarizeArgs(args: unknown): string {
	if (args === undefined || args === null) return "";
	if (typeof args === "string") return truncate(args);
	if (typeof args !== "object") return truncate(String(args));
	for (const [key, value] of Object.entries(args)) {
		if (INTERESTING_ARGS[key] === true && typeof value === "string") return truncate(value);
	}
	try {
		return truncate(JSON.stringify(args));
	} catch {
		return "";
	}
}

function summarizeResult(result: unknown): string {
	if (result === undefined || result === null) return "";
	if (typeof result === "string") return truncate(result);
	if (typeof result !== "object") return truncate(String(result));
	const content: unknown = "content" in result ? result.content : undefined;
	if (Array.isArray(content)) {
		const parts: string[] = [];
		for (const block of content) {
			if (
				typeof block === "object" &&
				block !== null &&
				"type" in block &&
				block.type === "text" &&
				"text" in block
			) {
				if (typeof block.text === "string") parts.push(block.text);
			}
		}
		if (parts.length > 0) return truncate(parts.join("\n"));
	}
	try {
		return truncate(JSON.stringify(result));
	} catch {
		return "";
	}
}

function joinParts(head: string, tail: string): string {
	if (!head) return tail;
	if (!tail) return head;
	return `${head}\n${tail}`;
}

function truncate(text: string): string {
	const normalized = text.replaceAll("\t", "  ");
	return normalized.length <= TOOL_TEXT_LIMIT ? normalized : `${normalized.slice(0, TOOL_TEXT_LIMIT)}\n…`;
}
