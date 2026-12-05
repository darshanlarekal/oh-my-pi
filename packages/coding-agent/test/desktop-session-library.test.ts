import { beforeEach, describe, expect, it } from "bun:test";
import * as fs from "node:fs/promises";
import * as path from "node:path";
import { setAgentDir } from "@oh-my-pi/pi-utils/dirs";
import { Settings } from "../src/config/settings";
import { DesktopProjects } from "../src/modes/desktop/projects";
import { cfgDesktopArchivedSessions, DesktopSessionLibrary } from "../src/modes/desktop/session-library";
import { loadPinnedSessionIds } from "../src/session/session-pins";
import { readSessionInfo } from "../src/session/session-listing";
import { SessionManager } from "../src/session/session-manager";
import { useSettingsSandbox } from "./helpers/tcodingagen35-settings";

const box = useSettingsSandbox();
beforeEach(() => setAgentDir(box.agentDir));

async function persistedSession(name: string): Promise<SessionManager> {
	const manager = SessionManager.create(box.cwd, box.path("sessions"));
	manager.appendMessage({ role: "user", content: `${name} prompt`, timestamp: 1 });
	await manager.ensureOnDisk();
	await manager.setSessionName(name, "user");
	await manager.flush();
	return manager;
}

describe("DesktopSessionLibrary", () => {
	it("persists pin and archive marks by durable session id across reloads", async () => {
		const manager = await persistedSession("Archive test");
		try {
			const info = await readSessionInfo(manager.getSessionFile()!);
			if (!info) throw new Error("session row was not readable");
			const settings = await Settings.loadIsolated({ cwd: box.cwd, agentDir: box.agentDir });
			const history = new DesktopProjects(false);
			history.setListing([info], false);
			const library = new DesktopSessionLibrary(settings, { sessionManager: manager }, history);
			await library.load();
			expect(history.snapshot(box.cwd, []).sessions[0]).toMatchObject({
				id: manager.getSessionFile()!,
				pinned: false,
				archived: false,
			});

			await library.apply({
				kind: "session-pin",
				value: manager.getSessionFile()!,
				answers: { value: "true" },
			});
			expect(history.snapshot(box.cwd, []).sessions[0].pinned).toBe(true);
			expect((await loadPinnedSessionIds()).has(manager.getSessionId())).toBe(true);

			await library.apply({
				kind: "session-archive",
				value: manager.getSessionFile()!,
				answers: { value: "true" },
			});
			expect(history.snapshot(box.cwd, []).sessions[0].archived).toBe(true);
			const reloaded = await Settings.loadIsolated({ cwd: box.cwd, agentDir: box.agentDir });
			expect(cfgDesktopArchivedSessions.get(reloaded)).toContain(manager.getSessionId());
			expect(await Bun.file(manager.getSessionFile()!).exists()).toBe(true);

			const second = new DesktopProjects(false);
			second.setListing([info], false);
			const restarted = new DesktopSessionLibrary(reloaded, { sessionManager: manager }, second);
			await restarted.load();
			expect(second.snapshot(box.cwd, []).sessions[0]).toMatchObject({
				pinned: true,
				archived: true,
			});

			await library.apply({
				kind: "session-pin",
				value: manager.getSessionFile()!,
				answers: { value: "false" },
			});
			expect(history.snapshot(box.cwd, []).sessions[0]).toMatchObject({
				pinned: false,
				archived: true,
			});
			expect((await loadPinnedSessionIds()).has(manager.getSessionId())).toBe(false);

			await library.apply({
				kind: "session-archive",
				value: manager.getSessionFile()!,
				answers: { value: "false" },
			});
			expect(history.snapshot(box.cwd, []).sessions[0].archived).toBe(false);
		} finally {
			await manager.close();
		}
	});

	it("renames the live transcript and an inactive saved transcript", async () => {
		const live = await persistedSession("Live original");
		let inactive: SessionManager | undefined;
		try {
			inactive = await persistedSession("Inactive original");
			const liveFile = live.getSessionFile()!;
			const inactiveFile = inactive.getSessionFile()!;
			const liveInfo = await readSessionInfo(liveFile);
			const inactiveInfo = await readSessionInfo(inactiveFile);
			if (!liveInfo || !inactiveInfo) throw new Error("session rows were not readable");
			await inactive.close();
			inactive = undefined;

			const settings = await Settings.loadIsolated({ cwd: box.cwd, agentDir: box.agentDir });
			const history = new DesktopProjects(false);
			history.setListing([liveInfo, inactiveInfo], false);
			const library = new DesktopSessionLibrary(settings, { sessionManager: live }, history);
			await library.load();

			await library.apply({
				kind: "session-rename",
				value: liveFile,
				answers: { value: "Live renamed" },
			});
			expect(live.getSessionName()).toBe("Live renamed");
			expect(history.snapshot(box.cwd, []).sessions.find(session => session.id === liveFile)?.label).toBe(
				"Live renamed",
			);

			await library.apply({
				kind: "session-rename",
				value: inactiveFile,
				answers: { value: "Inactive renamed" },
			});
			expect((await readSessionInfo(inactiveFile))?.title).toBe("Inactive renamed");
			expect(history.snapshot(box.cwd, []).sessions.find(session => session.id === inactiveFile)?.label).toBe(
				"Inactive renamed",
			);
		} finally {
			await live.close();
			await inactive?.close();
		}
	});

	it("keeps a missing path and an invalid mark staged as errors instead of mutating data", async () => {
		const manager = await persistedSession("Protected");
		try {
			const info = await readSessionInfo(manager.getSessionFile()!);
			if (!info) throw new Error("session row was not readable");
			const settings = await Settings.loadIsolated({ cwd: box.cwd, agentDir: box.agentDir });
			const history = new DesktopProjects(false);
			history.setListing([info], false);
			const library = new DesktopSessionLibrary(settings, { sessionManager: manager }, history);
			await library.load();

			await expect(
				library.apply({
					kind: "session-pin",
					value: path.join(box.path("sessions"), "missing.jsonl"),
					answers: { value: "true" },
				}),
			).rejects.toThrow("no longer available");
			await expect(
				library.apply({
					kind: "session-archive",
					value: manager.getSessionFile()!,
					answers: { value: "sometimes" },
				}),
			).rejects.toThrow("archived");
			await expect(
				library.apply({
					kind: "session-rename",
					value: manager.getSessionFile()!,
					answers: { value: "   " },
				}),
			).rejects.toThrow("session name");
			expect((await loadPinnedSessionIds()).has(manager.getSessionId())).toBe(false);
			expect(cfgDesktopArchivedSessions.get(settings)).not.toContain(manager.getSessionId());
		} finally {
			await manager.close();
		}
	});

	it("marks every alias of one session id and drops equivalent-path duplicates from the picker", async () => {
		const manager = await persistedSession("Alias test");
		try {
			const file = manager.getSessionFile()!;
			const alias = path.join(box.path("aliases"), path.basename(file));
			await fs.mkdir(path.dirname(alias), { recursive: true });
			await fs.symlink(file, alias);
			const info = await readSessionInfo(file);
			if (!info) throw new Error("session row was not readable");
			const history = new DesktopProjects(false);
			history.setMarks(new Set([manager.getSessionId()]), new Set([manager.getSessionId()]));
			history.setListing([info, { ...info, path: alias }], false);
			const sessions = history.snapshot(box.cwd, []).sessions;
			expect(sessions).toHaveLength(1);
			expect(sessions[0]).toMatchObject({ id: file, pinned: true, archived: true });
		} finally {
			await manager.close();
		}
	});
});
