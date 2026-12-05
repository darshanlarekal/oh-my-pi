import { Database } from "bun:sqlite";
import * as fs from "node:fs";
import * as path from "node:path";
import { getAgentDir } from "@oh-my-pi/pi-utils";
import { isSameProcess, processStartTime } from "../daemon/children";
import { type AutomationCron, nextAutomationCron } from "./automation-cron";

export const AUTOMATION_POLL_MS = 1_000;
export const MIN_AUTOMATION_INTERVAL_MS = 60_000;
const MAX_TIME = 8.64e15;
const MAX_EVENT_AUTOMATIONS = 32;
const EVENT_DEDUPE_LIMIT = 512;

export interface AutomationTarget {
	file: string;
	session_id: string;
	cwd: string;
	title: string;
}

export type AutomationOutcome = "completed" | "failed" | "blocked";
export type EventWatchState = "connecting" | "listening" | "reconnecting";

export interface AutomationEventTrigger {
	server: string;
	name: string;
	args: Record<string, unknown>;
	/** Binds a job to the config the user chose; a replacement cannot inherit it by name. */
	fingerprint: string;
}

export interface AutomationRecord extends AutomationTarget {
	id: string;
	prompt: string;
	interval_ms: number | null;
	cron: string | null;
	timezone: string | null;
	event_server: string | null;
	event_name: string | null;
	event_args: string | null;
	event_fingerprint: string | null;
	event_cursor: string | null;
	event_revision: number;
	event_state: EventWatchState | null;
	event_detail: string;
	next_at: number | null;
	paused: 0 | 1;
	last_at: number | null;
	status: AutomationOutcome | "running" | null;
	detail: string;
	run_token: string | null;
	run_pid: number | null;
	run_birth: number | null;
}

/** Closed-chat authorization lives outside the transcript. Copying a chat never copies its jobs. */
export function automationStorePath(): string {
	return path.join(getAgentDir(), "automations", "schedules.db");
}

function nextOccurrence(dueAt: number, interval: number, now: number): number | null {
	const next = dueAt + (Math.floor((now - dueAt) / interval) + 1) * interval;
	return next <= MAX_TIME ? next : null;
}

function nextRun(job: AutomationRecord, due: number, now: number): number | null {
	if (job.cron && job.timezone) return nextAutomationCron({ expression: job.cron, timezone: job.timezone }, now);
	return job.interval_ms === null ? null : nextOccurrence(due, job.interval_ms, now);
}

export class AutomationStore implements Disposable {
	readonly #db: Database;

	constructor(file = automationStorePath(), create = true) {
		if (create) fs.mkdirSync(path.dirname(file), { recursive: true, mode: 0o700 });
		this.#db = new Database(file, { create });
		this.#db.run("PRAGMA busy_timeout = 250");
		// The claim must survive before the turn can perform any external action.
		this.#db.run("PRAGMA foreign_keys = ON");
		this.#db.run("PRAGMA synchronous = FULL");
		if (create) {
			this.#db.run("PRAGMA journal_mode = WAL");
			this.#db.run(`CREATE TABLE IF NOT EXISTS schedules (
				id TEXT PRIMARY KEY NOT NULL,
				file TEXT NOT NULL,
				session_id TEXT NOT NULL,
				cwd TEXT NOT NULL,
				title TEXT NOT NULL,
				prompt TEXT NOT NULL,
				interval_ms INTEGER,
				next_at INTEGER,
				paused INTEGER NOT NULL DEFAULT 0,
				last_at INTEGER,
				status TEXT,
				detail TEXT NOT NULL DEFAULT '',
				run_token TEXT,
				run_pid INTEGER,
				run_birth INTEGER
			)`);
			this.#db.run("CREATE INDEX IF NOT EXISTS schedules_due ON schedules(next_at) WHERE paused = 0");
			this.#db.run("CREATE INDEX IF NOT EXISTS schedules_session ON schedules(session_id, file)");
			if (process.platform !== "win32") fs.chmodSync(file, 0o600);
		}
		this.#migrate();
	}

	#migrate(): void {
		const version = this.#db.query<{ user_version: number }, []>("PRAGMA user_version");
		if (version.get()!.user_version >= 1) return;
		this.#db
			.transaction(() => {
				if (version.get()!.user_version >= 1) return;
				this.#db.run(`
				ALTER TABLE schedules ADD COLUMN cron TEXT;
				ALTER TABLE schedules ADD COLUMN timezone TEXT;
				ALTER TABLE schedules ADD COLUMN event_server TEXT;
				ALTER TABLE schedules ADD COLUMN event_name TEXT;
				ALTER TABLE schedules ADD COLUMN event_args TEXT;
				ALTER TABLE schedules ADD COLUMN event_fingerprint TEXT;
				ALTER TABLE schedules ADD COLUMN event_cursor TEXT;
				ALTER TABLE schedules ADD COLUMN event_revision INTEGER NOT NULL DEFAULT 0;
				ALTER TABLE schedules ADD COLUMN event_state TEXT;
				ALTER TABLE schedules ADD COLUMN event_detail TEXT NOT NULL DEFAULT '';
				CREATE TABLE automation_event_seen (
					job_id TEXT NOT NULL REFERENCES schedules(id) ON DELETE CASCADE,
					event_id TEXT NOT NULL,
					PRIMARY KEY (job_id, event_id)
				);
				CREATE INDEX schedules_event ON schedules(event_server) WHERE event_server IS NOT NULL;
				PRAGMA user_version = 1;
			`);
			})
			.immediate();
	}

	static openExisting(file = automationStorePath()): AutomationStore | undefined {
		return fs.existsSync(file) ? new AutomationStore(file, false) : undefined;
	}

	[Symbol.dispose](): void {
		this.#db.close();
	}

	get version(): number {
		return this.#db.query<{ data_version: number }, []>("PRAGMA data_version").get()!.data_version;
	}

	list(): AutomationRecord[] {
		return this.#db
			.query<AutomationRecord, []>("SELECT * FROM schedules ORDER BY next_at IS NULL, next_at, last_at DESC")
			.all();
	}

	get(id: string): AutomationRecord | null {
		return this.#db.query<AutomationRecord, [string]>("SELECT * FROM schedules WHERE id = ?").get(id);
	}

	add(target: AutomationTarget, prompt: string, dueAt: number, intervalMs: number | null): string {
		if (!Number.isSafeInteger(dueAt) || dueAt < 0 || dueAt > MAX_TIME)
			throw new Error("Choose a valid first run time.");
		if (
			intervalMs !== null &&
			(!Number.isSafeInteger(intervalMs) || intervalMs < MIN_AUTOMATION_INTERVAL_MS || intervalMs > MAX_TIME)
		) {
			throw new Error("Enter a repeat interval of at least 1m (for example, 2h or 1d).");
		}
		const id = crypto.randomUUID();
		this.#db.run(
			"INSERT INTO schedules (id, file, session_id, cwd, title, prompt, next_at, interval_ms) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
			[id, target.file, target.session_id, target.cwd, target.title, prompt, dueAt, intervalMs],
		);
		return id;
	}

	addCron(target: AutomationTarget, prompt: string, cron: AutomationCron, now = Date.now()): string {
		const due = nextAutomationCron(cron, now);
		const id = crypto.randomUUID();
		this.#db.run(
			"INSERT INTO schedules (id, file, session_id, cwd, title, prompt, next_at, cron, timezone) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
			[id, target.file, target.session_id, target.cwd, target.title, prompt, due, cron.expression, cron.timezone],
		);
		return id;
	}

	addEvent(target: AutomationTarget, prompt: string, event: AutomationEventTrigger): string {
		return this.#db
			.transaction(() => {
				const count = this.#db
					.query<{ count: number }, []>("SELECT count(*) AS count FROM schedules WHERE event_server IS NOT NULL")
					.get()!.count;
				if (count >= MAX_EVENT_AUTOMATIONS)
					throw new Error(`Remove an MCP automation before adding more than ${MAX_EVENT_AUTOMATIONS}.`);
				const id = crypto.randomUUID();
				this.#db.run(
					`INSERT INTO schedules (id, file, session_id, cwd, title, prompt, event_server, event_name, event_args, event_fingerprint, event_state)
				VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'connecting')`,
					[
						id,
						target.file,
						target.session_id,
						target.cwd,
						target.title,
						prompt,
						event.server,
						event.name,
						JSON.stringify(event.args),
						event.fingerprint,
					],
				);
				return id;
			})
			.immediate();
	}

	eventWatches(): AutomationRecord[] {
		return this.#db
			.query<AutomationRecord, []>("SELECT * FROM schedules WHERE paused = 0 AND event_server IS NOT NULL")
			.all();
	}

	eventStatus(job: AutomationRecord, state: EventWatchState, detail: string): void {
		this.#db.run(
			`UPDATE schedules SET event_state = ?, event_detail = ?
			WHERE id = ? AND event_revision = ? AND paused = 0
			AND (event_state IS NOT ? OR event_detail IS NOT ?)`,
			[state, detail, job.id, job.event_revision, state, detail],
		);
	}

	/** Record the safe replay position and admit at most one pending turn, atomically. */
	recordEvent(job: AutomationRecord, cursor: string | null | undefined, eventId?: string, now = Date.now()): void {
		if (cursor === undefined && eventId === undefined) return;
		this.#db
			.transaction(() => {
				const row = this.get(job.id);
				if (!row || row.paused || row.event_revision !== job.event_revision || row.event_server === null) return;
				if (cursor !== undefined && row.event_cursor !== cursor) {
					this.#db.run("UPDATE schedules SET event_cursor = ? WHERE id = ?", [cursor, job.id]);
				}
				if (eventId === undefined) return;
				const inserted = this.#db.run(
					"INSERT OR IGNORE INTO automation_event_seen (job_id, event_id) VALUES (?, ?)",
					[job.id, eventId],
				);
				if (!inserted.changes) return;
				this.#db.run(
					`DELETE FROM automation_event_seen WHERE rowid IN (
					SELECT rowid FROM automation_event_seen WHERE job_id = ? ORDER BY rowid DESC LIMIT -1 OFFSET ?
				)`,
					[job.id, EVENT_DEDUPE_LIMIT],
				);
				if (row.next_at === null) {
					const due = Math.max(now, (row.last_at ?? -MIN_AUTOMATION_INTERVAL_MS) + MIN_AUTOMATION_INTERVAL_MS);
					this.#db.run("UPDATE schedules SET next_at = ? WHERE id = ?", [due, job.id]);
				}
			})
			.immediate();
	}

	due(now = Date.now()): AutomationRecord[] {
		return this.#db
			.query<AutomationRecord, [number]>(`SELECT s.* FROM schedules s
			WHERE s.paused = 0 AND s.next_at <= ? AND NOT EXISTS (
				SELECT 1 FROM schedules r WHERE r.session_id = s.session_id AND r.run_token IS NOT NULL
			) ORDER BY s.next_at`)
			.all(now);
	}

	hasWork(): boolean {
		return (
			this.#db
				.query(
					"SELECT 1 FROM schedules WHERE (paused = 0 AND (next_at IS NOT NULL OR event_server IS NOT NULL)) OR run_token IS NOT NULL LIMIT 1",
				)
				.get() !== null
		);
	}

	hasScheduledFile(file: string): boolean {
		return (
			this.#db
				.query(
					"SELECT 1 FROM schedules WHERE file = ? AND (next_at IS NOT NULL OR event_server IS NOT NULL OR run_token IS NOT NULL) LIMIT 1",
				)
				.get(file) !== null
		);
	}

	isRunningIn(file: string): boolean {
		return (
			this.#db.query("SELECT 1 FROM schedules WHERE file = ? AND run_token IS NOT NULL LIMIT 1").get(file) !== null
		);
	}

	/** Compare-and-swap under SQLite's writer lock, after taking the chat's writer lease. */
	claim(job: AutomationRecord, now = Date.now()): string | undefined {
		if (job.next_at === null || job.next_at > now) return;
		const token = crypto.randomUUID();
		const next = nextRun(job, job.next_at, now);
		const result = this.#db.run(
			`UPDATE schedules SET next_at = ?, last_at = ?, status = 'running', detail = '',
			run_token = ?, run_pid = ?, run_birth = ?
			WHERE id = ? AND next_at = ? AND paused = 0 AND run_token IS NULL AND NOT EXISTS (
				SELECT 1 FROM schedules WHERE session_id = ? AND run_token IS NOT NULL
			)`,
			[next, now, token, process.pid, processStartTime(process.pid) ?? null, job.id, job.next_at, job.session_id],
		);
		if (result.changes === 1) return token;
	}

	finish(id: string, token: string, outcome: AutomationOutcome, detail: string, now = Date.now()): void {
		this.#db
			.transaction(() => {
				const row = this.get(id);
				if (row?.run_token !== token) return;
				let next = row.next_at;
				// A turn longer than its interval must not create a busy loop of catch-up turns.
				if (next !== null && next <= now && (row.interval_ms !== null || row.cron)) next = nextRun(row, next, now);
				this.#db.run(
					`UPDATE schedules SET next_at = ?, status = ?, detail = ?,
				run_token = NULL, run_pid = NULL, run_birth = NULL WHERE id = ?`,
					[next, outcome, detail, id],
				);
			})
			.immediate();
	}

	/** A changed/deleted directory or chat must never redirect an unattended turn elsewhere. */
	blockTarget(job: AutomationRecord, detail: string, now = Date.now()): void {
		this.#db.run(
			`UPDATE schedules SET paused = 1, status = 'blocked', last_at = ?, detail = ?
			WHERE id = ? AND next_at = ? AND paused = 0 AND run_token IS NULL`,
			[now, detail, job.id, job.next_at],
		);
	}

	recoverInterrupted(): void {
		for (const row of this.#db
			.query<AutomationRecord, []>("SELECT * FROM schedules WHERE run_token IS NOT NULL")
			.all()) {
			if (row.run_token && row.run_pid !== null && !isSameProcess(row.run_pid, row.run_birth ?? undefined)) {
				this.finish(row.id, row.run_token, "failed", "OMP stopped during the run. It was not retried.");
			}
		}
	}

	change(id: string, sessionId: string, operation: "pause" | "resume" | "cancel", now = Date.now()): void {
		this.#db
			.transaction(() => {
				const job = this.get(id);
				if (job?.session_id !== sessionId)
					throw new Error("This automation no longer exists in the selected chat.");
				if (operation === "cancel") {
					this.#db.run("DELETE FROM schedules WHERE id = ?", [id]);
				} else if (job.event_server !== null && job.paused !== Number(operation === "pause")) {
					this.#db.run(
						`UPDATE schedules SET paused = ?, next_at = NULL, event_cursor = NULL, event_revision = event_revision + 1,
						event_state = 'connecting', event_detail = '' WHERE id = ?`,
						[operation === "pause" ? 1 : 0, id],
					);
				} else if (job.next_at !== null) {
					const next =
						operation === "resume" && job.paused && (job.cron || job.interval_ms !== null) && job.next_at <= now
							? nextRun(job, job.next_at, now)
							: job.next_at;
					this.#db.run("UPDATE schedules SET paused = ?, next_at = ? WHERE id = ?", [
						operation === "pause" ? 1 : 0,
						next,
						id,
					]);
				}
			})
			.immediate();
	}
}
