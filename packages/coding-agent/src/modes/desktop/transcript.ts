/**
 * Transcript projection: turns agent messages and live tool events into the
 * flat rows the native window draws. Tool rows are keyed by call id, so
 * parallel calls complete into their own row. Streaming text updates the last
 * assistant row at a bounded rate.
 */
import type { AgentMessage } from "@oh-my-pi/pi-agent-core";
import { isRecord } from "@oh-my-pi/pi-utils";
import { COLLAB_PROMPT_MESSAGE_TYPE } from "@oh-my-pi/pi-wire";
import type { AgentSessionEvent } from "../../session/agent-session-events";
import { buildSessionContext } from "../../session/session-context";
import type { SessionEntry } from "../../session/session-entries";
import { loadEntriesFromFile } from "../../session/session-loader";
import { migrateToCurrentVersion } from "../../session/session-migrations";
import { titleTextFromSkillPrompt } from "../../session/transcript/skill-title-input";
import { isUserTurnInitiator, SKILL_PROMPT_MESSAGE_TYPE } from "../../session/transcript/messages";
import type { DesktopChoice, DesktopRow } from "./binding";

const STREAM_FLUSH_MS = 40;
const TOOL_TEXT_LIMIT = 2_000;
/** Rows sent to the window until the user jumps into older history. */
const RECENT_ROWS = 250;
/** Bound the duplicate parse while the live worker restores the session. */
const MAX_PREVIEW_BYTES = 32 * 1024 * 1024;
const PROMPT_ID_PREFIX = "prompt:";
const PROMPT_PREVIEW_LENGTH = 512;
const MAX_RECONCILE_DELTAS = 16;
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
	latest?: AgentMessage;
}

/** One row per visible message or tool call. */
export class DesktopTranscript {
	#sink: RowSink;
	#rows: DesktopRow[] = [];
	#hidden = 0;
	#oldestRevealed: string | undefined;
	#toolRows = new Map<string, number>();
	#dirtyRows = new Set<number>();
	#optimisticUser: string | undefined;
	#stream: StreamingRow | undefined;
	#flushTimer: NodeJS.Timeout | undefined;
	#closed = false;

	constructor(sink: RowSink) {
		this.#sink = sink;
	}

	hydrate(messages: readonly AgentMessage[], entryIds?: readonly (string | undefined)[]): void {
		this.#oldestRevealed = undefined;
		this.#replace(messages, entryIds, true);
	}

	reconcile(messages: readonly AgentMessage[], entryIds?: readonly (string | undefined)[]): void {
		this.#replace(messages, entryIds, false);
	}

	promptHistory(): DesktopChoice[] {
		const prompts: DesktopChoice[] = [];
		for (let index = this.#rows.length - 1; index >= 0; index--) {
			const row = this.#rows[index];
			if (row.kind !== "user" || row.id === undefined) continue;
			const preview = row.text.slice(0, PROMPT_PREVIEW_LENGTH).replace(/\s+/g, " ").trim();
			prompts.push({
				id: row.id.slice(PROMPT_ID_PREFIX.length),
				label: row.text.length > PROMPT_PREVIEW_LENGTH ? `${preview}…` : preview,
			});
		}
		return prompts;
	}

	/** Expand only when the selected prompt predates the current window. Live row indices stay unchanged. */
	revealPrompt(entryId: string): string | undefined {
		const rowId = `${PROMPT_ID_PREFIX}${entryId}`;
		const index = this.#rows.findIndex(row => row.id === rowId && row.kind === "user");
		if (index < 0) return undefined;
		if (index < this.#hidden) {
			this.#oldestRevealed = rowId;
			this.#hidden = index;
			this.#publishRows();
		}
		return rowId;
	}

	#replace(
		messages: readonly AgentMessage[],
		entryIds: readonly (string | undefined)[] | undefined,
		force: boolean,
	): void {
		const next = rowsFromMessages(messages, entryIds);
		const oldest = this.#oldestRevealed ? next.findIndex(row => row.id === this.#oldestRevealed) : -1;
		if (oldest < 0) this.#oldestRevealed = undefined;
		const recent = Math.max(0, next.length - RECENT_ROWS);
		const hidden = oldest < 0 ? recent : Math.min(recent, oldest);
		let replace = force || hidden !== this.#hidden || next.length !== this.#rows.length;
		if (!replace) {
			for (let index = hidden; index < next.length; index++) {
				const row = next[index];
				const prior = this.#rows[index];
				if (
					row.kind !== prior.kind ||
					row.label !== prior.label ||
					row.text !== prior.text ||
					row.id !== prior.id ||
					row.summary !== prior.summary
				) {
					this.#dirtyRows.add(index);
					if (this.#dirtyRows.size > MAX_RECONCILE_DELTAS) {
						replace = true;
						break;
					}
				}
			}
		}
		if (this.#flushTimer !== undefined) {
			clearTimeout(this.#flushTimer);
			this.#flushTimer = undefined;
		}
		this.#optimisticUser = undefined;
		this.#stream = undefined;
		this.#rows = next;
		this.#hidden = hidden;
		this.#toolRows.clear();
		for (const [index, row] of this.#rows.entries()) {
			if (row.kind === "tool" && row.id !== undefined) this.#toolRows.set(row.id, index);
		}
		if (replace) this.#publishRows();
		else for (const index of this.#dirtyRows) this.#publishRow(index);
		this.#dirtyRows.clear();
	}

	#publishRows(): void {
		this.#sink.setRows(visibleRows(this.#rows, this.#hidden));
	}

	#publishRow(index: number): void {
		if (index < this.#hidden) return;
		this.#sink.setRow(this.#hidden === 0 ? index : index - this.#hidden + 1, this.#rows[index]!);
	}

	/** Show a submitted prompt before the provider stream starts. */
	addUser(text: string): void {
		this.#optimisticUser = text;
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
		this.#dirtyRows.clear();
		this.#stream = undefined;
		if (this.#flushTimer !== undefined) {
			clearTimeout(this.#flushTimer);
			this.#flushTimer = undefined;
		}
	}

	#messageStart(message: AgentMessage): void {
		if (message.role === "user" || message.role === "custom") {
			const turn = userTurn(message);
			if (turn && this.#optimisticUser !== turn.text) {
				this.#append({ kind: "user", label: turn.label, text: turn.text });
			}
			this.#optimisticUser = undefined;
			return;
		}
		if (message.role === "assistant") {
			const text = messageText(message);
			if (text.length === 0) return;
			this.#stream = { index: this.#rows.length };
			this.#append({ kind: "assistant", label: "Assistant", text });
		}
	}

	#messageUpdate(message: AgentMessage): void {
		if (message.role !== "assistant") return;
		const row = this.#stream;
		if (row) {
			row.latest = message;
			this.#scheduleFlush(row.index);
			return;
		}
		const text = messageText(message);
		if (text.length === 0) return;
		this.#stream = { index: this.#rows.length };
		this.#append({ kind: "assistant", label: "Assistant", text });
	}

	#messageEnd(message: AgentMessage): void {
		if (message.role !== "assistant") return;
		const stream = this.#stream;
		const text = messageText(message);
		if (stream) {
			const row = this.#rows[stream.index]!;
			row.text = text || (stream.latest && messageText(stream.latest)) || row.text;
			this.#dirtyRows.delete(stream.index);
			this.#publishRow(stream.index);
			this.#stream = undefined;
		} else if (text) {
			this.#append({ kind: "assistant", label: "Assistant", text });
		}
		for (const call of toolCalls(message)) this.#toolStart(call.id, call.name, call.arguments);
		const failure = assistantFailure(message);
		if (failure) this.#append(failure);
	}

	#toolStart(id: string, name: string, args: unknown): void {
		if (this.#toolRows.has(id)) return;
		const index = this.#rows.length;
		this.#toolRows.set(id, index);
		this.#append(toolRow(id, name, args));
	}

	#toolUpdate(id: string, partial: unknown): void {
		const index = this.#toolRows.get(id);
		if (index === undefined) return;
		const row = this.#rows[index];
		if (!row) return;
		row.text = summarizeResult(partial);
		this.#scheduleFlush(index);
	}

	#toolEnd(id: string, name: string, result: unknown, isError: boolean): void {
		const index = this.#toolRows.get(id);
		const row = index === undefined ? undefined : this.#rows[index];
		if (index === undefined || !row) return;
		finishTool(row, name, result, isError);
		this.#dirtyRows.delete(index);
		this.#toolRows.delete(id);
		this.#publishRow(index);
	}

	#append(row: DesktopRow): void {
		const index = this.#rows.length;
		this.#rows.push(row);
		this.#publishRow(index);
	}

	#scheduleFlush(index: number): void {
		if (this.#closed) return;
		this.#dirtyRows.add(index);
		if (this.#flushTimer !== undefined) return;
		this.#flushTimer = setTimeout(() => {
			this.#flushTimer = undefined;
			const stream = this.#stream;
			if (stream?.latest) {
				this.#rows[stream.index].text = messageText(stream.latest);
				stream.latest = undefined;
			}
			for (const dirty of this.#dirtyRows) this.#publishRow(dirty);
			this.#dirtyRows.clear();
		}, STREAM_FLUSH_MS);
	}
}

/** Paint the persisted branch without opening a writer, hydrating blobs, or starting the agent. */
export async function readDesktopChatPreview(file: string, sessionId: string): Promise<DesktopRow[] | undefined> {
	const size = Bun.file(file).size;
	if (size === 0 || size > MAX_PREVIEW_BYTES) return undefined;
	const entries = await loadEntriesFromFile(file);
	const header = entries[0];
	if (header?.type !== "session" || header.id !== sessionId) return undefined;
	migrateToCurrentVersion(entries);
	const journal = entries.filter((entry): entry is SessionEntry => entry.type !== "session");
	const { messages, messageEntryIds } = buildSessionContext(journal, undefined, undefined, {
		transcript: true,
		includeMessageEntryIds: true,
	});
	const rows = rowsFromMessages(messages, messageEntryIds);
	return visibleRows(rows, Math.max(0, rows.length - RECENT_ROWS));
}

function visibleRows(rows: DesktopRow[], hidden: number): DesktopRow[] {
	if (hidden === 0) return rows;
	const visible = rows.slice(hidden - 1);
	visible[0] = {
		kind: "notice",
		label: "History",
		text: `${hidden} earlier rows are hidden. Use Jump to message to see them.`,
	};
	return visible;
}

function rowsFromMessages(messages: readonly AgentMessage[], entryIds?: readonly (string | undefined)[]): DesktopRow[] {
	const rows: DesktopRow[] = [];
	const toolRows = new Map<string, number>();
	for (let index = 0; index < messages.length; index++) {
		const message = messages[index];
		const entryId = entryIds?.[index];
		if (message.role === "user" || message.role === "custom") {
			const turn = userTurn(message);
			if (turn) {
				const row: DesktopRow = { kind: "user", label: turn.label, text: turn.text };
				if (entryId !== undefined) row.id = `${PROMPT_ID_PREFIX}${entryId}`;
				rows.push(row);
			}
			continue;
		}
		if (message.role === "assistant") {
			const text = messageText(message);
			if (text.length > 0) {
				const row: DesktopRow = { kind: "assistant", label: "Assistant", text };
				if (entryId !== undefined) row.id = `reply:${entryId}`;
				rows.push(row);
			}
			for (const call of toolCalls(message)) {
				toolRows.set(call.id, rows.length);
				rows.push(toolRow(call.id, call.name, call.arguments));
			}
			const failure = assistantFailure(message);
			if (failure) {
				if (entryId !== undefined) failure.id = `failure:${entryId}`;
				rows.push(failure);
			}
			continue;
		}
		if (message.role === "toolResult") {
			const index = toolRows.get(message.toolCallId);
			const row = index === undefined ? undefined : rows[index];
			if (index === undefined || !row) continue;
			finishTool(row, message.toolName, message, message.isError);
		}
	}
	return rows;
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

interface UserTurn {
	label: string;
	text: string;
}

/** The sender of a writable-collab guest's prompt, as the host recorded it. */
function collabSender(message: Extract<AgentMessage, { role: "custom" }>): string {
	const details = message.details;
	if (isRecord(details) && typeof details.from === "string") {
		const from = details.from.trim();
		if (from.length > 0) return from;
	}
	return "Remote";
}

/**
 * A row's label and text: the local "You" prompt, a `/skill:` draft, an
 * attachment marker, or a remote collab guest's prompt under its sender.
 */
function userTurn(message: AgentMessage): UserTurn | undefined {
	if (message.role === "custom") {
		if (message.display === false || !isUserTurnInitiator(message)) return undefined;
		const text =
			message.customType === SKILL_PROMPT_MESSAGE_TYPE
				? (titleTextFromSkillPrompt(message) ?? "[Skill]")
				: messageText(message);
		if (text.length === 0) return undefined;
		const label = message.customType === COLLAB_PROMPT_MESSAGE_TYPE ? `${collabSender(message)} (remote)` : "You";
		return { label, text };
	}
	if (message.role !== "user") return undefined;
	const text = messageText(message);
	if (text.length > 0) return { label: "You", text };
	const content: unknown = "content" in message ? message.content : undefined;
	if (!Array.isArray(content)) return undefined;
	for (const block of content) {
		if (typeof block === "object" && block !== null && "type" in block && block.type === "image") {
			return { label: "You", text: "[Image]" };
		}
	}
	return undefined;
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

function assistantFailure(message: Extract<AgentMessage, { role: "assistant" }>): DesktopRow | undefined {
	const { stopReason, errorMessage } = message;
	if (stopReason === "aborted")
		return { kind: "error", label: "Interrupted", text: errorMessage || "Turn interrupted." };
	if (stopReason === "error") return { kind: "error", label: "Error", text: errorMessage || "The turn failed." };
	return undefined;
}

function toolRow(id: string, name: string, args: unknown): DesktopRow {
	return { id, kind: "tool", label: name, summary: summarizeArgs(args), text: "" };
}

function finishTool(row: DesktopRow, name: string, result: unknown, isError: boolean): void {
	row.kind = isError ? "toolError" : "toolResult";
	row.label = name;
	row.text = summarizeResult(result);
}

function truncate(text: string): string {
	const normalized = text.replaceAll("\t", "  ");
	return normalized.length <= TOOL_TEXT_LIMIT ? normalized : `${normalized.slice(0, TOOL_TEXT_LIMIT)}\n…`;
}
