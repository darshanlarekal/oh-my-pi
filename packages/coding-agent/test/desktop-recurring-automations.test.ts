import { describe, expect, it } from "bun:test";
import { Database } from "bun:sqlite";
import * as fs from "node:fs/promises";
import * as path from "node:path";
import { TempDir } from "@oh-my-pi/pi-utils";
import { normalizeAutomationCron } from "../src/session/automation-cron";
import { AutomationStore } from "../src/session/automation-store";
import { loadEntriesFromFile } from "../src/session/session-loader";
import { waitFor } from "./fixtures/daemon-harness";
import { EVENT_NAME, EVENT_SERVER, serveMcpPushEvents } from "./fixtures/mcp-push-http";

const MIN = 60_000;
const due = Date.UTC(2030, 0, 1);
const target = { file: "/tmp/alpha.jsonl", session_id: "alpha", cwd: "/tmp", title: "Alpha" };

async function firstLine(child: Bun.Subprocess<"pipe", "pipe", "pipe">): Promise<string> {
	const reader = child.stdout.pipeThrough(new TextDecoderStream()).getReader();
	let text = "";
	try {
		while (true) {
			const next = await reader.read();
			if (next.done) throw new Error(await new Response(child.stderr).text());
			text += next.value;
			const newline = text.indexOf("\n");
			if (newline !== -1) return text.slice(0, newline);
		}
	} finally {
		reader.releaseLock();
	}
}

describe("Desktop recurring automation persistence", () => {
	it("claims each occurrence once across connections and skips missed intervals without drifting", () => {
		using temp = TempDir.createSync("@omp-automation-claims-");
		using desktop = new AutomationStore(temp.join("jobs.db"));
		using worker = AutomationStore.openExisting(temp.join("jobs.db"))!;
		const id = desktop.add(target, "Review the last run", due, MIN);
		const other = desktop.add(target, "Run in the same chat", due, null);
		const now = due + 3 * MIN + 1;
		const stale = worker.get(id)!;
		const claim = desktop.claim(desktop.get(id)!, now)!;
		expect(worker.claim(stale, now)).toBeUndefined();
		expect(worker.claim(worker.get(other)!, now)).toBeUndefined();
		worker.finish(id, claim, "completed", "", due + 5 * MIN + 9);
		expect(desktop.get(id)).toMatchObject({ status: "completed", last_at: now, next_at: due + 6 * MIN });
		const next = desktop.get(id)!;
		expect(desktop.claim(next, due + 6 * MIN - 1)).toBeUndefined();
		expect(worker.claim(next, due + 6 * MIN)).toBeDefined();
		expect(desktop.get(id)?.next_at).toBe(due + 7 * MIN);
	});

	it("persists pause and cancellation from a different window, including during a run", () => {
		using temp = TempDir.createSync("@omp-automation-pause-");
		using desktop = new AutomationStore(temp.join("jobs.db"));
		using closed = AutomationStore.openExisting(temp.join("jobs.db"))!;
		const id = desktop.add(target, "Review every hour", due, 60 * MIN);
		const stale = closed.get(id)!;
		desktop.change(id, target.session_id, "pause");
		expect(closed.claim(stale, due)).toBeUndefined();
		closed.change(id, target.session_id, "resume", due + 90 * MIN);
		expect(desktop.get(id)).toMatchObject({ paused: 0, next_at: due + 120 * MIN });
		const token = closed.claim(closed.get(id)!, due + 120 * MIN)!;
		desktop.change(id, target.session_id, "pause");
		closed.finish(id, token, "completed", "", due + 121 * MIN);
		expect(desktop.get(id)).toMatchObject({ paused: 1, status: "completed" });
		closed.change(id, target.session_id, "cancel");
		expect(desktop.due(due + 999 * MIN)).toEqual([]);
	});

	it("keeps weekday cron runs at local time across daylight saving and skips missed occurrences", () => {
		using temp = TempDir.createSync("@omp-cron-plan-");
		using store = new AutomationStore(temp.join("jobs.db"));
		const schedule = normalizeAutomationCron("0 9 * * MON-FRI", "America/New_York");
		const before = Date.UTC(2030, 2, 8, 13);
		const friday = Date.UTC(2030, 2, 8, 14);
		const monday = Date.UTC(2030, 2, 11, 13);
		const tuesday = Date.UTC(2030, 2, 12, 13);
		const id = store.addCron(target, "Weekday check", schedule, before);
		expect(store.due(friday - 1)).toEqual([]);
		const claim = store.claim(store.due(friday)[0], friday)!;
		expect(store.get(id)?.next_at).toBe(monday);
		store.finish(id, claim, "completed", "", monday + 1);
		expect(store.get(id)?.next_at).toBe(tuesday);
		store.change(id, target.session_id, "pause", tuesday);
		store.change(id, target.session_id, "resume", tuesday + 1);
		expect(store.get(id)?.next_at).toBe(Date.UTC(2030, 2, 13, 13));
		expect(() => normalizeAutomationCron("* * * * * *", "UTC")).toThrow("five fields");
		expect(() => normalizeAutomationCron("* * * * *", "Mars/Olympus")).toThrow("Time zone:");
		expect(() => store.addCron(target, "never", normalizeAutomationCron("70 * * * *", "UTC"), before)).toThrow(
			"Cron:",
		);
	});

	it("opens an existing schedule database without losing the next run of an interval job", () => {
		using temp = TempDir.createSync("@omp-cron-migrate-");
		const file = temp.join("jobs.db");
		const old = new Database(file);
		old.run(`CREATE TABLE schedules (
			id TEXT PRIMARY KEY, file TEXT, session_id TEXT, cwd TEXT, title TEXT, prompt TEXT, interval_ms INTEGER,
			next_at INTEGER, paused INTEGER DEFAULT 0, last_at INTEGER, status TEXT, detail TEXT DEFAULT '',
			run_token TEXT, run_pid INTEGER, run_birth INTEGER
		)`);
		old.run(
			"INSERT INTO schedules (id,file,session_id,cwd,title,prompt,interval_ms,next_at) VALUES (?,?,?,?,?,?,?,?)",
			["old", target.file, target.session_id, target.cwd, target.title, "Old interval", MIN, due],
		);
		old.close();
		using upgraded = AutomationStore.openExisting(file)!;
		const existing = upgraded.due(due)[0];
		const token = upgraded.claim(existing, due)!;
		upgraded.finish(existing.id, token, "completed", "", due);
		expect(upgraded.due(due + MIN)).toMatchObject([{ id: "old", prompt: "Old interval", status: "completed" }]);
	});

	it("does not queue duplicate MCP events after reopening or from a cancelled stream after resume", () => {
		using temp = TempDir.createSync("@omp-event-dedupe-");
		using ui = new AutomationStore(temp.join("jobs.db"));
		using runner = AutomationStore.openExisting(temp.join("jobs.db"))!;
		const id = ui.addEvent(target, "Check build", {
			server: "local",
			name: "check.finished",
			args: {},
			fingerprint: "fixture",
		});
		const watch = runner.eventWatches()[0];
		expect(runner.due(due)).toEqual([]);
		runner.recordEvent(watch, "1", "first", due);
		const token = runner.claim(runner.due(due)[0], due)!;
		runner.finish(id, token, "completed", "", due);
		using reopened = AutomationStore.openExisting(temp.join("jobs.db"))!;
		expect(reopened.eventWatches()[0].event_cursor).toBe("1");
		reopened.recordEvent(watch, "1", "first", due + MIN);
		expect(reopened.due(due + MIN)).toEqual([]);
		ui.change(id, target.session_id, "pause");
		ui.change(id, target.session_id, "resume");
		runner.recordEvent(watch, "stale", "second", due + MIN);
		const current = reopened.eventWatches()[0];
		expect(current.event_cursor).toBeNull();
		expect(reopened.due(due + MIN)).toEqual([]);
		reopened.recordEvent(current, "2", "second", due + 1);
		reopened.recordEvent(current, "3", "third", due + 2);
		expect(reopened.due(due + MIN)).toMatchObject([{ id, next_at: due + MIN, event_cursor: "3" }]);
	});
});

it.skipIf(process.platform !== "linux")(
	"the real OMP daemon runs time and MCP jobs after the chat exits without granting unattended approvals",
	async () => {
		using temp = TempDir.createSync("@omp-auto-e2e-");
		const home = temp.path();
		const agentDir = temp.join("agent");
		const runtime = temp.join("run");
		const cwd = temp.join("project");
		await fs.mkdir(runtime, { mode: 0o700 });
		await fs.mkdir(cwd);
		await Bun.write(
			path.join(agentDir, "config.yml"),
			"models:\n  offline: true\ntools:\n  approval:\n    bash: prompt\n",
		);
		const env = {
			HOME: home,
			PATH: process.env.PATH ?? "/usr/bin:/bin",
			XDG_RUNTIME_DIR: runtime,
			PI_CODING_AGENT_DIR: agentDir,
			OMP_DAEMON_DIR: temp.join("daemon"),
			CI: "1",
		};
		const fake = Bun.spawn(
			[process.execPath, path.join(import.meta.dir, "rpc-wire/fake-openai-server.ts"), agentDir],
			{
				env,
				stdin: "pipe",
				stdout: "pipe",
				stderr: "pipe",
			},
		);
		const src = path.resolve(import.meta.dir, "../src");
		const evalOmp = (code: string) =>
			Bun.spawn([process.execPath, "-e", code], {
				cwd,
				env,
				stdin: "pipe",
				stdout: "pipe",
				stderr: "pipe",
			});
		let owner: Bun.Subprocess<"pipe", "pipe", "pipe"> | undefined;
		const mcp = serveMcpPushEvents();
		try {
			if (!(await firstLine(fake)).startsWith("READY ")) throw new Error("The local model fixture did not start.");
			await Bun.write(
				path.join(agentDir, "mcp.json"),
				JSON.stringify({
					mcpServers: { [EVENT_SERVER]: { type: "http", url: mcp.server.url.href } },
				}),
			);
			owner = evalOmp(`
			import { SessionManager } from ${JSON.stringify(path.join(src, "session/session-manager.ts"))};
			import { AutomationStore } from ${JSON.stringify(path.join(src, "session/automation-store.ts"))};
			import { ensureAutomationService } from ${JSON.stringify(path.join(src, "session/automation-service.ts"))};
			import { closeDaemonClient } from ${JSON.stringify(path.join(src, "daemon/client.ts"))};
			import { prepareAutomationEvent } from ${JSON.stringify(path.join(src, "session/automation-events.ts"))};
			import { discoverSessionAuthStorage } from ${JSON.stringify(path.join(src, "session/auth-broker-config.ts"))};
			const cwd = process.cwd();
			const manager = SessionManager.create(cwd, ${JSON.stringify(temp.join("sessions"))});
			manager.appendModelChange("fake/fake-model");
			await manager.setSessionName("Automation chat", "user");
			await manager.ensureOnDisk();
			await manager.flush();
			if (!manager.claimExactJournal()) throw new Error("The chat did not get its lease");
			using store = new AutomationStore();
			await ensureAutomationService();
			const chat = { file: manager.getSessionFile(), session_id: manager.getSessionId(), cwd, title: "Automation chat" };
			const id = store.add(chat, "Background check", Date.now(), 60_000);
			const auth = await discoverSessionAuthStorage();
			let eventId;
			try {
				const event = await prepareAutomationEvent(${JSON.stringify(EVENT_SERVER)}, ${JSON.stringify(EVENT_NAME)}, '{"region":"local"}', auth, AbortSignal.timeout(10_000));
				eventId = store.addEvent(chat, "Check the build result", event);
			} finally {
				auth.close();
			}
			console.log(JSON.stringify({ chat, id, eventId }));
			for await (const _ of Bun.stdin.stream()) {}
			await manager.close();
			await closeDaemonClient();
			process.exit(0);
		`);
			const { chat, id, eventId } = JSON.parse(await firstLine(owner)) as {
				chat: typeof target;
				id: string;
				eventId: string;
			};
			using store = AutomationStore.openExisting(path.join(agentDir, "automations/schedules.db"))!;
			const originalJournal = await Bun.file(chat.file).text();
			// The daemon runs in a separate process; wait across a real scheduler tick with the lease held.
			await Bun.sleep(1_200);
			expect(await Bun.file(chat.file).text()).toBe(originalJournal);
			expect(store.get(id)?.last_at).toBeNull();
			owner.stdin.end();
			expect(await owner.exited).toBe(0);
			const result = await waitFor(
				() => {
					const job = store.get(id);
					return job?.status && job.status !== "running" ? job : undefined;
				},
				"the detached recurring turn",
				15_000,
			);
			expect(result).toMatchObject({ status: "completed", detail: "" });
			expect(result.next_at!).toBeGreaterThan(result.last_at!);
			const lines = await loadEntriesFromFile(chat.file);
			const messages = lines.filter(entry => entry.type === "message").map(entry => entry.message);
			expect(messages.filter(message => message.role === "user")).toHaveLength(1);
			expect(messages.findLast(message => message.role === "assistant")?.content).toContainEqual({
				type: "text",
				text: "pong",
			});

			const stream = await waitFor(() => mcp.streams[0], "the detached MCP subscription", 8_000);
			expect(stream).toMatchObject({ cursor: null, nameHeader: EVENT_NAME, regionHeader: "local" });
			const occurrence = {
				name: EVENT_NAME,
				timestamp: new Date().toISOString(),
				eventId: "finish-1",
				cursor: "valid",
				data: { message: "payload-not-a-prompt" },
			};
			stream.notify("event", { ...occurrence, cursor: "wrong-subscription" }, -100);
			stream.notify("event", { ...occurrence, cursor: "invalid", data: {} });
			await waitFor(() => store.get(eventId)?.event_cursor === "invalid", "the invalid event to be skipped");
			expect(store.get(eventId)).toMatchObject({ next_at: null, last_at: null });
			stream.notify("event", occurrence);
			await waitFor(
				() => store.get(eventId)?.status === "completed",
				"the valid event to run in the closed chat",
				10_000,
			);
			const afterEvent = await Bun.file(chat.file).text();
			expect(afterEvent).toContain("Check the build result");
			expect(afterEvent).not.toContain("payload-not-a-prompt");
			stream.end();
			const resumed = await waitFor(() => mcp.streams[1], "the event stream to reconnect", 8_000);
			expect(resumed.cursor).toBe("valid");
			resumed.notify("event", { ...occurrence, cursor: "replayed" });
			await waitFor(() => store.get(eventId)?.event_cursor === "replayed", "the replayed ID to be seen");
			expect(store.get(eventId)?.next_at).toBeNull();
			store.change(eventId, chat.session_id, "pause");

			const cron = store.addCron(
				chat,
				"Hourly check",
				normalizeAutomationCron("0 * * * *", "UTC"),
				Date.now() - 3_600_000,
			);
			await waitFor(() => store.get(cron)?.status === "completed", "the due cron run in the closed chat", 10_000);
			expect(await Bun.file(chat.file).text()).toContain("Hourly check");

			const forbidden = temp.join("approval-must-not-write");
			const blocked = store.add(chat, `run_command echo test > ${forbidden}`, Date.now(), null);
			const outcome = await waitFor(
				() => {
					const job = store.get(blocked);
					return job?.status && job.status !== "running" ? job : undefined;
				},
				"the denied headless approval",
				15_000,
			);
			expect(await Bun.file(forbidden).exists()).toBe(false);
			expect(outcome).toMatchObject({ status: "blocked", next_at: null });

			const replaced = store.add({ ...chat, session_id: "different-session" }, "Do not deliver", Date.now(), MIN);
			const invalid = await waitFor(
				() => store.get(replaced)?.status && store.get(replaced),
				"the replaced chat guard",
				7_000,
			);
			expect(invalid).toMatchObject({ status: "blocked", paused: 1, detail: expect.stringContaining("replaced") });
		} finally {
			owner?.kill();
			const stop = evalOmp(`
			import { probeDaemon } from ${JSON.stringify(path.join(src, "daemon/client.ts"))};
			const daemon = await probeDaemon();
			if (daemon) {
				try { await daemon.request({ op: "shutdown" }); } finally { daemon.close(); }
			}
		`);
			try {
				await Promise.race([stop.exited, Bun.sleep(3_000)]);
			} finally {
				stop.kill();
				fake.kill();
				await Promise.allSettled([owner?.exited, fake.exited, stop.exited]);
				await mcp.server.stop(true);
			}
		}
	},
	40_000,
);
