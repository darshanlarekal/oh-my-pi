/**
 * Contract: the Automations dashboard reads every saved session's newest
 * `scheduled_prompts` snapshot without opening it, changes a closed session by
 * appending a locked snapshot, refuses a journal owned by another process, and
 * keeps paused prompts from firing or blocking others in a live scheduler.
 */
import { describe, expect, it } from "bun:test";
import { scheduler as eventLoop } from "node:timers/promises";
import { TempDir } from "@oh-my-pi/pi-utils";
import {
	changeDesktopAutomation,
	describeDesktopAutomations,
	resolveDesktopAutomationTiming,
	SavedDesktopAutomations,
} from "../src/modes/desktop/automations";
import type { DesktopSession } from "../src/modes/desktop/binding";
import {
	PromptScheduler,
	readScheduledPrompts,
	SCHEDULED_PROMPTS_CUSTOM_TYPE,
	type ScheduledPrompt,
	type ScheduledPromptDelivery,
	type ScheduledPromptsEntryData,
} from "../src/session/scheduled-prompts";
import { loadSessionFile } from "../src/session/session-loader";
import { SessionManager } from "../src/session/session-manager";
import type { SessionStorage } from "../src/session/session-storage";

const MIN = 60_000;

function row(filePath: string, sessionId: string): DesktopSession {
	return { id: filePath, sessionId, label: "Test", group: "Today", projectPath: "", pinned: false, archived: false };
}

/** A scheduler over an empty session with a manually advanced clock. */
function fakeScheduler(
	deliver: (prompt: ScheduledPrompt) => ScheduledPromptDelivery | Promise<ScheduledPromptDelivery>,
) {
	let now = 0;
	const timers = new Set<{ at: number; fire: () => void }>();
	const snapshots: ScheduledPromptsEntryData[] = [];
	const delivered: string[] = [];
	const scheduler = new PromptScheduler({
		entries: () => [],
		persist: data => {
			snapshots.push(data);
		},
		deliver: async prompt => {
			const outcome = await deliver(prompt);
			if (outcome === "done") delivered.push(prompt.text);
			return outcome;
		},
		clock: {
			now: () => now,
			setTimer: (fire, delayMs) => {
				const timer = { at: now + delayMs, fire };
				timers.add(timer);
				return () => timers.delete(timer);
			},
		},
	});
	const advance = async (ms: number): Promise<void> => {
		now += ms;
		for (const timer of [...timers].sort((a, b) => a.at - b.at)) {
			if (timer.at > now || !timers.delete(timer)) continue;
			timer.fire();
			for (let i = 0; i < 10; i++) await eventLoop.yield();
		}
	};
	return { scheduler, delivered, advance, persisted: () => snapshots.at(-1) };
}

/** Write a persisted session holding one scheduled prompt; returns its file, id and the scheduler. */
async function persistedSession(temp: TempDir) {
	const manager = SessionManager.create(temp.path(), temp.join("sessions"));
	const scheduler = new PromptScheduler({
		entries: () => manager.getEntriesView(),
		persist: data => manager.appendCustomEntry(SCHEDULED_PROMPTS_CUSTOM_TYPE, data),
		deliver: async () => "done",
	});
	scheduler.add("check the deploy", Date.now() + 2 * 60 * MIN);
	await manager.ensureOnDisk();
	const file = manager.getSessionFile();
	if (!file) throw new Error("Expected a session file");
	const sessionId = manager.getSessionId();
	await manager.close();
	return { file, sessionId };
}

async function snapshotAt(file: string) {
	const { entries } = await loadSessionFile(file);
	return readScheduledPrompts(entries);
}

describe("describeDesktopAutomations", () => {
	it("sorts soonest first and renders pause state", () => {
		const due = new Date(2030, 0, 2, 3, 4).getTime();
		const rows = describeDesktopAutomations([
			{ id: 2, text: "second", dueAt: due + MIN, createdAt: 0, paused: true },
			{ id: 1, text: "first\nline\u0007", dueAt: due, createdAt: 0 },
		]);
		expect(rows.map(entry => entry.id)).toEqual([1, 2]);
		expect(rows[0].paused).toBe(false);
		expect(rows[0].due).toBe(
			new Intl.DateTimeFormat(undefined, { dateStyle: "short", timeStyle: "short" }).format(due),
		);
		expect(rows[0].text).not.toContain("\n");
		expect(rows[0].text).not.toContain("\u0007");
		expect(rows[1].paused).toBe(true);
	});
});

describe("PromptScheduler paused prompts", () => {
	it("does not fire a paused prompt and never blocks another", async () => {
		const { scheduler, delivered, advance, persisted } = fakeScheduler(() => "done");
		const paused = scheduler.add("paused", MIN);
		scheduler.add("active", 2 * MIN);
		expect(scheduler.pause(paused.id)).toBe(true);
		expect(scheduler.pause(paused.id)).toBe(true);
		expect(persisted()?.prompts.find(prompt => prompt.id === paused.id)?.paused).toBe(true);

		scheduler.start();
		await advance(2 * MIN);
		expect(delivered).toEqual(["active"]);
		expect(scheduler.prompts.map(prompt => prompt.text)).toEqual(["paused"]);

		expect(scheduler.resume(paused.id)).toBe(true);
		await advance(0);
		expect(delivered).toEqual(["active", "paused"]);
		expect(scheduler.prompts).toEqual([]);
	});

	it("never replays a prompt paused while its delivery was being admitted", async () => {
		const admitting = Promise.withResolvers<void>();
		const result = Promise.withResolvers<ScheduledPromptDelivery>();
		const { scheduler, delivered, advance, persisted } = fakeScheduler(() => {
			admitting.resolve();
			return result.promise;
		});
		const prompt = scheduler.add("in flight", MIN);
		scheduler.start();
		const tick = advance(MIN);
		await admitting.promise;
		scheduler.pause(prompt.id);
		result.resolve("done");
		await tick;

		expect(delivered).toEqual(["in flight"]);
		expect(persisted()?.prompts).toEqual([]);
		expect(scheduler.resume(prompt.id)).toBe(false);
	});

	it("persists pause through a reload of the journal", async () => {
		await using temp = await TempDir.create("@automations-pause-");
		const { file, sessionId } = await persistedSession(temp);
		const automations = new SavedDesktopAutomations();
		const [rowBefore] = await automations.read([row(file, sessionId)]);
		expect(rowBefore.prompts).toHaveLength(1);

		await automations.change(row(file, sessionId), rowBefore.prompts[0].id, "pause");
		expect((await snapshotAt(file)).prompts[0].paused).toBe(true);

		const [rowAfter] = await automations.read([row(file, sessionId)]);
		expect(rowAfter.prompts[0].paused).toBe(true);
	});
});

describe("SavedDesktopAutomations cold changes", () => {
	it("pauses, resumes and cancels a closed session without opening it", async () => {
		await using temp = await TempDir.create("@automations-cold-");
		const { file, sessionId } = await persistedSession(temp);
		const automations = new SavedDesktopAutomations();
		const [entry] = await automations.read([row(file, sessionId)]);
		const id = entry.prompts[0].id;

		await automations.change(row(file, sessionId), id, "pause");
		expect((await snapshotAt(file)).prompts[0]).toMatchObject({ id, paused: true });

		await automations.change(row(file, sessionId), id, "resume");
		expect((await snapshotAt(file)).prompts[0].paused).toBe(false);

		await automations.change(row(file, sessionId), id, "cancel");
		expect((await snapshotAt(file)).prompts).toEqual([]);
		await expect(automations.change(row(file, sessionId), id, "pause")).rejects.toThrow("no longer pending");
	});

	it("skips a stale row and refuses to change a journal that belongs to another session", async () => {
		await using temp = await TempDir.create("@automations-stale-");
		const { file, sessionId } = await persistedSession(temp);
		const before = await Bun.file(file).text();
		const automations = new SavedDesktopAutomations();

		expect(await automations.read([row(file, sessionId)])).toHaveLength(1);
		expect(await automations.read([row(file, "another-session")])).toEqual([]);
		await expect(automations.change(row(file, "another-session"), 1, "cancel")).rejects.toThrow("no longer");
		expect(await Bun.file(file).text()).toBe(before);
	});

	it("skips missing files and refuses a journal another process owns without side effects", async () => {
		await using temp = await TempDir.create("@automations-owned-");
		const { file, sessionId } = await persistedSession(temp);
		const before = await Bun.file(file).text();
		const automations = new SavedDesktopAutomations();
		expect(await automations.read([row(temp.join("missing.jsonl"), "missing")])).toEqual([]);

		const storage = {
			isSessionOwnedElsewhere: () => true,
			withSessionFileLockSync: (_path: string, operation: () => unknown) => operation(),
			readTextSync: () => before,
		} as unknown as SessionStorage;
		const guarded = new SavedDesktopAutomations({ storage });
		const [entry] = await new SavedDesktopAutomations().read([row(file, sessionId)]);
		await expect(guarded.change(row(file, sessionId), entry.prompts[0].id, "pause")).rejects.toThrow(
			"another omp process",
		);
		expect(await Bun.file(file).text()).toBe(before);
	});

	it("uses the live scheduler for an open row", async () => {
		const { scheduler } = fakeScheduler(() => "done");
		const prompt = scheduler.add("live", Date.now() + MIN);
		const automations = new SavedDesktopAutomations({ live: () => scheduler });
		const [entry] = await automations.read([row("", "live")]);
		expect(entry.prompts.map(({ id, text }) => ({ id, text }))).toEqual([{ id: prompt.id, text: "live" }]);
		await automations.change(row("", "live"), prompt.id, "pause");
		expect(scheduler.prompts[0].paused).toBe(true);
		expect(() => changeDesktopAutomation(scheduler, 99, "cancel")).toThrow("no longer pending");
	});
});

describe("Desktop automation timing", () => {
	it("uses the requested first run independently of the repeat interval", async () => {
		const now = new Date(2030, 4, 12, 10, 15).getTime();
		const reset = async () => undefined;
		expect(await resolveDesktopAutomationTiming("5m", "", reset, now)).toEqual({
			dueAt: now + 5 * MIN,
			intervalMs: null,
		});
		expect(await resolveDesktopAutomationTiming("11:00", "2h30m", reset, now)).toEqual({
			dueAt: now + 45 * MIN,
			intervalMs: 150 * MIN,
		});
		await expect(resolveDesktopAutomationTiming("later?", "", reset, now)).rejects.toThrow(
			'First run: Unknown time "later?"',
		);
		await expect(resolveDesktopAutomationTiming("5m", "11:00", reset, now)).rejects.toThrow("Repeat every:");
		await expect(resolveDesktopAutomationTiming("5m", "30s", reset, now)).rejects.toThrow("at least 1m");
		await expect(resolveDesktopAutomationTiming("9999999999999999d", "", reset, now)).rejects.toThrow("too long");
	});
});
