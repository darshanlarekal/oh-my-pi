import type { AgentSession, SessionStats } from "../../session/agent-session";
import type { SessionEntry } from "../../session/session-entries";
import { formatProviderName } from "../view-model/chrome/format";
import type {
	DesktopAction,
	DesktopAnswer,
	DesktopContextBody,
	DesktopContextPage,
	DesktopContextUsage,
} from "./binding";
import { exportDesktopFile } from "./export-session";

/** Entries per raw page. The native panel appends pages instead of rewriting. */
export const DESKTOP_CONTEXT_PAGE_SIZE = 64;
/** Ceiling for one selected entry sent to the window; the window applies its own smaller draw bound. */
export const DESKTOP_CONTEXT_BODY_LIMIT = 16_000;

const U32_MAX = 0xffff_ffff;
const TIMESTAMP_FORMAT = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

type UsageSession = Pick<AgentSession, "getContextUsage">;
type PageSession = Pick<AgentSession, "model" | "getContextUsage" | "getSessionStats" | "sessionManager">;
type ManagerSession = Pick<AgentSession, "sessionManager">;

interface ContextNumbers {
	used?: number;
	limit?: number;
}

function errorMessage(error: unknown): string {
	return error instanceof Error ? error.message : String(error);
}

function u32(value: unknown): number | undefined {
	if (typeof value !== "number" || !Number.isFinite(value)) return undefined;
	return Math.max(0, Math.min(U32_MAX, Math.round(value)));
}

function readNumbers(session: UsageSession): ContextNumbers {
	const usage = session.getContextUsage();
	const numbers: ContextNumbers = {};
	const used = u32(usage?.tokens);
	if (used !== undefined) numbers.used = used;
	const limit = u32(usage?.contextWindow);
	if (limit && limit > 0) numbers.limit = limit;
	return numbers;
}

/**
 * The meter's current numbers: the provider-anchored context tokens actually
 * in use and the model's window. A model without a known window leaves `limit`
 * absent rather than inventing one.
 */
export function readDesktopContextUsage(session: UsageSession): DesktopContextUsage {
	const { used, limit } = readNumbers(session);
	const usage: DesktopContextUsage = {};
	if (used !== undefined) usage.used = used;
	if (limit !== undefined) usage.limit = limit;
	return usage;
}

function formatCount(value: number | undefined): string | undefined {
	if (value === undefined || !Number.isFinite(value)) return undefined;
	const whole = Math.max(0, Math.round(value)).toString();
	let grouped = "";
	for (let index = 0; index < whole.length; index++) {
		if (index > 0 && (whole.length - index) % 3 === 0) grouped += ",";
		grouped += whole[index];
	}
	return grouped;
}

function pushField(fields: DesktopAnswer[], label: string, value: string | number | undefined): void {
	if (value === undefined) return;
	const shown = typeof value === "number" ? formatCount(value) : value;
	if (shown === undefined) return;
	fields.push({ id: label, value: shown });
}

function formatTimestamp(value: string | number | undefined): string | undefined {
	if (value === undefined || value === "") return undefined;
	const parsed = new Date(value);
	if (Number.isNaN(parsed.getTime())) return undefined;
	return TIMESTAMP_FORMAT.format(parsed);
}

function entryTime(entry: SessionEntry): number | string {
	if (entry.type === "message") {
		const stamp: unknown = entry.message.timestamp;
		if (typeof stamp === "number" && Number.isFinite(stamp)) return stamp;
		if (typeof stamp === "string" && stamp) return stamp;
	}
	return entry.timestamp;
}

function entryTimeLabel(entry: SessionEntry): string {
	const stamp = entryTime(entry);
	return formatTimestamp(stamp) ?? (typeof stamp === "number" ? "" : stamp);
}

function entryRole(entry: SessionEntry): string {
	switch (entry.type) {
		case "message":
			return entry.message.role;
		case "custom_message":
			return entry.customType || "custom";
		default:
			return entry.type;
	}
}

function contextFields(
	session: PageSession,
	entryCount: number,
	numbers: ContextNumbers,
	stats: SessionStats,
): DesktopAnswer[] {
	const manager = session.sessionManager;
	const header = manager.getHeader();
	const latest = manager.getEntriesView().at(-1);
	const fields: DesktopAnswer[] = [];
	const model = session.model;
	if (model) {
		pushField(fields, "Model", model.name?.trim() || model.id);
		pushField(fields, "Provider", formatProviderName(model.provider));
	}
	pushField(fields, "Session", manager.getSessionName()?.trim() || manager.getSessionId());
	pushField(fields, "Session Created", formatTimestamp(header?.timestamp));
	const lastActivity = latest ? entryTime(latest) : header?.timestamp;
	pushField(fields, "Last Activity", formatTimestamp(lastActivity));
	pushField(fields, "Raw entries", entryCount);
	pushField(fields, "Messages", stats.totalMessages);
	pushField(fields, "User messages", stats.userMessages);
	pushField(fields, "Assistant messages", stats.assistantMessages);
	pushField(fields, "Tool calls", stats.toolCalls);
	pushField(fields, "Tool results", stats.toolResults);
	pushField(fields, "Context used", numbers.used);
	pushField(fields, "Context limit", numbers.limit);
	pushField(fields, "Input", stats.tokens.input);
	pushField(fields, "Output", stats.tokens.output);
	pushField(fields, "Cache read", stats.tokens.cacheRead);
	pushField(fields, "Cache write", stats.tokens.cacheWrite);
	// A separate reasoning count exists only when the provider reports one;
	// zero is not evidence either way, so it is left out.
	if (stats.tokens.reasoning > 0) pushField(fields, "Reasoning", stats.tokens.reasoning);
	pushField(fields, "Total tokens", stats.tokens.total);
	return fields;
}

function readCursor(value: string): { offset: number; after: string } {
	if (value === "") return { offset: 0, after: "" };
	const match = /^([1-9]\d*):(.+)$/.exec(value);
	const offset = match ? Number(match[1]) : NaN;
	if (!match || !Number.isSafeInteger(offset)) throw new Error("The raw message page cursor is invalid.");
	return { offset, after: match[2] };
}

/**
 * One page of active-branch entries, oldest first, plus current session stats.
 * A cursor names both an offset and the entry directly before it. After a
 * rewind, a mismatched anchor restarts the list instead of splicing branches.
 */
export function readDesktopContextPage(session: PageSession, action: DesktopAction): DesktopContextPage {
	const requestId = action.answers.requestId ?? "";
	try {
		const branch = session.sessionManager.getBranchView();
		const cursor = readCursor(action.value);
		const reset = cursor.offset !== 0 && branch[cursor.offset - 1]?.id !== cursor.after;
		const offset = reset ? 0 : cursor.offset;
		const summaryOnly = !reset && offset > 0 && action.answers.summaryOnly === "true";
		const end = summaryOnly ? offset : Math.min(branch.length, offset + DESKTOP_CONTEXT_PAGE_SIZE);
		const messages = [];
		for (let index = offset; index < end; index++) {
			const entry = branch[index];
			messages.push({ id: entry.id, role: entryRole(entry), time: entryTimeLabel(entry) });
		}
		const numbers = readNumbers(session);
		return {
			requestId,
			fields: contextFields(session, branch.length, numbers, session.getSessionStats()),
			messages,
			nextCursor: end < branch.length ? `${end}:${branch[end - 1].id}` : "",
			reset,
			error: "",
		};
	} catch (error) {
		return { requestId, fields: [], messages: [], nextCursor: "", reset: false, error: errorMessage(error) };
	}
}

function boundPreview(text: string): string {
	if (text.length <= DESKTOP_CONTEXT_BODY_LIMIT) return text;
	let end = DESKTOP_CONTEXT_BODY_LIMIT;
	const last = text.charCodeAt(end - 1);
	if (last >= 0xd800 && last <= 0xdbff) end--;
	return `${text.slice(0, end)}\n… preview truncated`;
}

/**
 * The selected entry's own record. The id must still be on the active branch,
 * so a row from a session that was switched away from cannot be read back.
 */
export function readDesktopContextBody(session: ManagerSession, action: DesktopAction): DesktopContextBody {
	const requestId = action.answers.requestId ?? "";
	try {
		const id = action.value;
		if (!id) throw new Error("No entry was selected.");
		const entry = session.sessionManager.getBranchView().find(candidate => candidate.id === id);
		if (!entry) throw new Error("This entry is not part of the active session branch.");
		return { requestId, id, text: boundPreview(JSON.stringify(entry, null, 2)), error: "" };
	} catch (error) {
		return { requestId, id: action.value, text: "", error: errorMessage(error) };
	}
}

/**
 * Write the active branch as raw JSONL: the authoritative header followed by
 * its branch entries, nothing reconstructed and nothing collected from
 * subagents or another session. The file export helper stages privately and
 * publishes atomically; the dialog fallback never chooses overwrite.
 */
export async function exportDesktopContext(session: ManagerSession, file: string, overwrite: boolean): Promise<string> {
	const manager = session.sessionManager;
	const header = manager.getHeader();
	if (!header) throw new Error("Save this session before exporting it.");
	const entries = manager.getBranch();
	return exportDesktopFile(file, ".jsonl", overwrite, async pending => {
		const writer = Bun.file(pending).writer();
		try {
			writer.write(`${JSON.stringify(header)}\n`);
			let chunk = "";
			for (const entry of entries) {
				chunk += `${JSON.stringify(entry)}\n`;
				if (chunk.length >= 1_048_576) {
					writer.write(chunk);
					chunk = "";
				}
			}
			if (chunk) writer.write(chunk);
			await writer.end();
		} catch (error) {
			await Promise.try(() => writer.end()).catch(() => undefined);
			throw error;
		}
	});
}
