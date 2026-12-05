/** Desktop projections plus the journal-backed `/schedule` rows, which run only in an open chat. */
import { formatDuration, logger, sanitizeText } from "@oh-my-pi/pi-utils";
import { type AutomationRecord, MIN_AUTOMATION_INTERVAL_MS } from "../../session/automation-store";
import {
	parseScheduleDuration,
	PromptScheduler,
	readScheduledPrompts,
	resolveScheduleWhen,
	SCHEDULED_PROMPTS_CUSTOM_TYPE,
	type ScheduledPrompt,
	type ScheduledPromptsEntryData,
} from "../../session/scheduled-prompts";
import { parseSessionContent, visitEntriesFromFileStream } from "../../session/session-loader";
import { generateId } from "../../session/session-migrations";
import { currentRuntimeIdentity } from "../../session/runtime-identity";
import { FileSessionStorage, type SessionStorage } from "../../session/session-storage";
import type { CustomEntry } from "../../session/session-entries";
import { TRUNCATE_LENGTHS } from "../../utils/render-utils";
import { singleLine, truncateToWidth } from "../../utils/text-width";
import type { DesktopSession } from "./binding";

/** One scheduled prompt as the Automations dashboard renders it. */
export interface DesktopAutomation {
	id: number;
	/** Single-line, control-character-free preview safe to display. */
	text: string;
	/** Due time in the user's local locale. */
	due: string;
	dueAt: number;
	paused: boolean;
}

export type DesktopAutomationOperation = "pause" | "resume" | "cancel";

export interface SavedDesktopAutomationsOptions {
	/** Storage used to read and lock cold session journals; defaults to file storage. */
	storage?: SessionStorage;
	/** The live scheduler for an open/unsaved row, or undefined when it is closed. */
	live?: (session: DesktopSession) => PromptScheduler | undefined;
	now?: () => number;
}

interface SnapshotCacheEntry {
	mtimeMs: number;
	size: number;
	prompts: readonly ScheduledPrompt[];
}

/** A row that no longer names a readable journal for its session; expected churn, not an error. */
class StaleSessionError extends Error {}

const dateFormat = new Intl.DateTimeFormat(undefined, { dateStyle: "short", timeStyle: "short" });
const preview = (text: string): string =>
	truncateToWidth(singleLine(sanitizeText(text)).trim(), TRUNCATE_LENGTHS.CONTENT);
const COLD_READ_CONCURRENCY = 4;

/** Display-safe automation rows, soonest first. */
export function describeDesktopAutomations(prompts: readonly ScheduledPrompt[]): DesktopAutomation[] {
	return [...prompts]
		.sort((a, b) => a.dueAt - b.dueAt || a.id - b.id)
		.map(prompt => ({
			id: prompt.id,
			text: preview(prompt.text),
			due: dateFormat.format(prompt.dueAt),
			dueAt: prompt.dueAt,
			paused: prompt.paused === true,
		}));
}

export function describeBackgroundAutomation(job: AutomationRecord): {
	text: string;
	due: string;
	dueAt: number;
	paused: boolean;
	cadence: string;
	eventState?: string;
	lastRun: string;
	status: string;
	detail: string;
} {
	const event = job.event_server !== null;
	return {
		text: preview(job.prompt),
		due: job.next_at === null ? "" : dateFormat.format(job.next_at),
		dueAt: job.next_at ?? Infinity,
		paused: job.paused === 1,
		cadence: event
			? preview(`${job.event_server} / ${job.event_name}`)
			: job.cron
				? `${job.cron} · ${job.timezone}`
				: job.interval_ms === null
					? "Once"
					: `Every ${formatDuration(job.interval_ms)}`,
		eventState: event ? (job.event_state ?? "connecting") : undefined,
		lastRun: job.last_at === null ? "" : dateFormat.format(job.last_at),
		status: job.status ?? "",
		detail: truncateToWidth(sanitizeText(job.detail || job.event_detail), TRUNCATE_LENGTHS.CONTENT),
	};
}

/** Apply one operation through a live scheduler; throws a user-facing reason when the id is gone. */
export function changeDesktopAutomation(
	scheduler: PromptScheduler,
	id: number,
	operation: DesktopAutomationOperation,
): void {
	const changed =
		operation === "pause"
			? scheduler.pause(id)
			: operation === "resume"
				? scheduler.resume(id)
				: scheduler.cancel(id);
	if (!changed) throw new Error(`Scheduled prompt #${id} is no longer pending.`);
}

export async function resolveDesktopAutomationTiming(
	when: string,
	repeat: string,
	resetAt: () => Promise<number | undefined>,
	now = Date.now(),
): Promise<{ dueAt: number; intervalMs: number | null }> {
	let intervalMs: number | null = null;
	if (repeat.trim()) {
		const duration = parseScheduleDuration(repeat.trim());
		if (
			duration === undefined ||
			!Number.isSafeInteger(duration) ||
			duration < MIN_AUTOMATION_INTERVAL_MS ||
			duration > 8.64e15
		) {
			throw new Error("Repeat every: enter an interval of at least 1m, such as 2h or 1d.");
		}
		intervalMs = duration;
	}
	const timing = await resolveScheduleWhen(when, now, resetAt);
	if ("message" in timing) throw new Error(`First run: ${timing.message}`);
	return { dueAt: timing.dueAt, intervalMs };
}

export class SavedDesktopAutomations {
	readonly #storage: SessionStorage;
	readonly #live: ((session: DesktopSession) => PromptScheduler | undefined) | undefined;
	readonly #now: () => number;
	readonly #cache = new Map<string, SnapshotCacheEntry>();

	constructor(options: SavedDesktopAutomationsOptions = {}) {
		this.#storage = options.storage ?? new FileSessionStorage();
		this.#live = options.live;
		this.#now = options.now ?? Date.now;
	}

	/**
	 * Automations for the given verified rows, only where at least one exists.
	 * Saved rows are read in bounded parallel batches and memoized by file
	 * `mtimeMs`/size; a closed or missing row is skipped instead of failing the
	 * whole list.
	 */
	async read(
		rows: readonly DesktopSession[],
		signal?: AbortSignal,
	): Promise<Array<{ session: DesktopSession; prompts: DesktopAutomation[] }>> {
		const results: ({ session: DesktopSession; prompts: DesktopAutomation[] } | undefined)[] = [];
		let cursor = 0;
		const worker = async (): Promise<void> => {
			for (;;) {
				const index = cursor++;
				if (index >= rows.length) return;
				signal?.throwIfAborted();
				const session = rows[index];
				try {
					const live = this.#live?.(session);
					if (live) {
						const prompts = describeDesktopAutomations(live.prompts);
						if (prompts.length > 0) results[index] = { session, prompts };
						continue;
					}
					const prompts = describeDesktopAutomations(await this.#readSaved(session, signal));
					if (prompts.length > 0) results[index] = { session, prompts };
				} catch (error) {
					if (signal?.aborted) throw signal.reason;
					const code = (error as NodeJS.ErrnoException | undefined)?.code;
					const stale = error instanceof StaleSessionError || code === "ENOENT" || code === "ENOTDIR";
					const log = stale ? logger.debug : logger.warn;
					log("Desktop could not read a session's automations", {
						sessionFile: session.id,
						error: error instanceof Error ? error.message : String(error),
					});
				}
			}
		};
		await Promise.all(Array.from({ length: Math.min(COLD_READ_CONCURRENCY, rows.length) }, () => worker()));
		signal?.throwIfAborted();
		return results.filter((entry): entry is { session: DesktopSession; prompts: DesktopAutomation[] } => !!entry);
	}

	/** Pause, resume or cancel one prompt on a live session, or cold-append a new snapshot to a closed one. */
	async change(session: DesktopSession, id: number, operation: DesktopAutomationOperation): Promise<void> {
		if (!Number.isSafeInteger(id)) throw new Error(`Scheduled prompt #${id} is no longer pending.`);
		const live = this.#live?.(session);
		if (live) {
			changeDesktopAutomation(live, id, operation);
			return;
		}
		this.#changeSaved(session, id, operation);
	}

	async #readSaved(session: DesktopSession, signal?: AbortSignal): Promise<readonly ScheduledPrompt[]> {
		const filePath = session.id;
		if (!filePath) throw new StaleSessionError("This session has no saved file to read.");
		const cacheKey = `${session.sessionId}\u0000${filePath}`;
		let stat: { mtimeMs: number; size: number };
		try {
			const value = await Bun.file(filePath).stat();
			stat = { mtimeMs: value.mtimeMs, size: value.size };
		} catch (error) {
			this.#cache.delete(cacheKey);
			throw error;
		}
		const cached = this.#cache.get(cacheKey);
		if (cached && cached.mtimeMs === stat.mtimeMs && cached.size === stat.size) return cached.prompts;

		let headerId: string | undefined;
		let latest: ScheduledPromptsEntryData | undefined;
		let first = true;
		await visitEntriesFromFileStream(
			filePath,
			entry => {
				if (first) {
					first = false;
					if (entry.type === "session") headerId = entry.id;
				}
				if (entry.type === "custom" && entry.customType === SCHEDULED_PROMPTS_CUSTOM_TYPE) {
					latest = readScheduledPrompts([entry]);
				}
			},
			{ shouldContinue: () => !signal?.aborted },
		);
		signal?.throwIfAborted();
		if (headerId !== session.sessionId)
			throw new StaleSessionError("This session file is no longer the one in the list.");
		const prompts = latest?.prompts ?? [];
		this.#cache.set(cacheKey, { mtimeMs: stat.mtimeMs, size: stat.size, prompts });
		return prompts;
	}

	/**
	 * Append a fresh snapshot under the cross-process lock, after refusing a
	 * journal another live omp process owns. The target must still be the row's
	 * session and a `.jsonl` journal, so a stale or forged id cannot edit an
	 * unrelated path.
	 */
	#changeSaved(session: DesktopSession, id: number, operation: DesktopAutomationOperation): void {
		const filePath = session.id;
		if (!filePath || !filePath.endsWith(".jsonl")) {
			throw new Error("This session has no saved journal to change.");
		}
		const withLock = this.#storage.withSessionFileLockSync;
		const readSync = this.#storage.readTextSync;
		if (!withLock || !readSync) {
			throw new Error("This session's storage does not support safe automation changes.");
		}
		try {
			withLock.call(this.#storage, filePath, () => {
				const ownedElsewhere = this.#storage.isSessionOwnedElsewhere?.(filePath) === true;
				if (ownedElsewhere) {
					throw new Error("This session is open in another omp process; change its automations there.");
				}
				const content = readSync.call(this.#storage, filePath);
				const parsed = parseSessionContent(content);
				const header = parsed.entries[0];
				if (parsed.invalidHeader || header?.type !== "session" || header.id !== session.sessionId) {
					throw new Error("This session is no longer the one in the list.");
				}
				const data = readScheduledPrompts(parsed.entries);
				const next = applyAutomationOperation(data.prompts, id, operation);
				if (next === data.prompts) return;
				const ids = new Set(parsed.entries.map(entry => entry.id));
				const entry: CustomEntry<ScheduledPromptsEntryData> = {
					type: "custom",
					customType: SCHEDULED_PROMPTS_CUSTOM_TYPE,
					data: { nextId: data.nextId, prompts: next },
					id: generateId(ids),
					parentId: parsed.entries.at(-1)?.id ?? null,
					timestamp: new Date(this.#now()).toISOString(),
					runtime: currentRuntimeIdentity(),
				};
				const line = `${content.endsWith("\n") || content.length === 0 ? "" : "\n"}${JSON.stringify(entry)}\n`;
				const writer = this.#storage.openWriter(filePath, { flags: "a" });
				try {
					if (!writer.appendSync) throw new Error("This session's storage cannot append safely.");
					writer.appendSync(line);
					writer.flushSync?.();
				} finally {
					void writer.close();
				}
			});
		} catch (error) {
			if (error instanceof Error) throw error;
			throw new Error(`Could not change scheduled prompt #${id}: ${String(error)}`);
		}
		this.#cache.delete(`${session.sessionId}\u0000${filePath}`);
	}
}

/** Returns `prompts` unchanged for an idempotent pause/resume, or throws when the id is gone. */
function applyAutomationOperation(
	prompts: readonly ScheduledPrompt[],
	id: number,
	operation: DesktopAutomationOperation,
): readonly ScheduledPrompt[] {
	const target = prompts.find(prompt => prompt.id === id);
	if (!target) throw new Error(`Scheduled prompt #${id} is no longer pending.`);
	if (operation === "cancel") return prompts.filter(prompt => prompt.id !== id);
	const paused = operation === "pause";
	if ((target.paused === true) === paused) return prompts;
	return prompts.map(prompt => (prompt.id === id ? { ...prompt, paused } : prompt));
}
