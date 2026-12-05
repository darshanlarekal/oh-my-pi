import { describe, expect, it } from "bun:test";
import * as path from "node:path";
import { TempDir } from "@oh-my-pi/pi-utils";
import { parseArgs } from "../src/cli/args";
import type {
	DesktopAction,
	DesktopAutomationsDashboard,
	DesktopChatPreview,
	DesktopDialog,
	DesktopPromptHistory,
	DesktopRow,
	DesktopSideQuestionUpdate,
	DesktopTab,
	DesktopWindowBinding,
	DesktopWorkspace,
} from "../src/modes/desktop/binding";
import { DesktopWindowSessions } from "../src/modes/desktop/desktop-window";
import type {
	DesktopSessionLaunch,
	DesktopSessionMessage,
	DesktopSessionPort,
} from "../src/modes/desktop/session-wire";
import { CURRENT_SESSION_VERSION, type FileEntry } from "../src/session/session-entries";

const projectA = "/workspace/alpha";
const projectB = "/workspace/beta";
const fileA = `${projectA}/alpha.jsonl`;

function workspace(projectPath: string, title: string, activeSessionId = ""): DesktopWorkspace {
	const project = { path: projectPath, label: title };
	return {
		title,
		projectName: title,
		projectPath,
		branch: "",
		activeSessionId,
		sessionId: `${projectPath}/session`,
		modelId: "",
		modelLabel: "",
		modelProvider: "",
		effortId: "",
		planAvailable: false,
		planActive: false,
		startOnHome: false,
		sessionSwitched: false,
		efforts: [],
		sessions: [],
		models: [],
		projects: [project],
		preferences: {
			colorScheme: "system",
			tabLayout: "side",
			steeringMode: "one-at-a-time",
			titleGenerator: "off",
			titleModelId: "",
			defaultModelId: "",
			followUpBehavior: "queue",
			keepPanelOpen: false,
			zoomPercent: 100,
			notifications: false,
			defaultWorktree: false,
			pinchToZoom: false,
			wrapCode: false,
			questionSubmit: "enter",
		},
		browserPreferences: { toolEnabled: true, openLinks: true },
		openedProject: "",
		projectsLoading: false,
		providers: [],
		version: "test",
	};
}

interface VisibleChat {
	workspace?: DesktopWorkspace;
	tabs: DesktopTab[];
	closedTabs: DesktopTab[];
	rows: DesktopRow[];
	preview?: DesktopChatPreview;
	promptHistory?: DesktopPromptHistory;
	revealedPrompt?: string;
	automations?: DesktopAutomationsDashboard;
	busy: boolean;
	switching: boolean;
	dialog: DesktopDialog | null;
	status: string;
	sendResults: { tabId: string; error: string }[];
	sideUpdates: { tabId: string; update: DesktopSideQuestionUpdate }[];
}

interface SessionDriver {
	launch: DesktopSessionLaunch;
	actions: DesktopAction[];
	post(message: DesktopSessionMessage): void;
	finish(code: number): void;
	shutdowns: number;
	holdExit?: boolean;
}

interface WindowFixture {
	window: DesktopWindowSessions;
	visible: VisibleChat;
	a: SessionDriver;
	sessions: SessionDriver[];
	tabA: string;
	previewed: Promise<DesktopChatPreview>;
}

function testWindow(noSession = false): WindowFixture {
	const visible: VisibleChat = {
		tabs: [],
		closedTabs: [],
		rows: [],
		busy: false,
		switching: false,
		dialog: null,
		status: "",
		sendResults: [],
		sideUpdates: [],
	};
	const previewed = Promise.withResolvers<DesktopChatPreview>();
	const view: DesktopWindowBinding = {
		setTabs: (tabs, closed) => {
			visible.tabs = tabs;
			visible.closedTabs = closed;
		},
		setWorkspace: snapshot => {
			visible.workspace = snapshot;
		},
		setActiveChat: chat => {
			visible.workspace = chat.workspace;
			visible.rows = chat.rows.slice();
			visible.busy = chat.busy;
			visible.status = chat.status;
			visible.dialog = chat.dialog ?? null;
			visible.preview = undefined;
			visible.switching = false;
		},
		setRows: rows => {
			visible.rows = rows.slice();
		},
		setRow: (index, row) => {
			visible.rows[index] = row;
		},
		setPromptHistory: history => {
			visible.promptHistory = history;
		},
		revealPrompt: rowId => {
			visible.revealedPrompt = rowId;
		},
		updateSideQuestions: (tabId, update) => visible.sideUpdates.push({ tabId, update }),
		setBusy: busy => {
			visible.busy = busy;
		},
		setSwitching: switching => {
			if (!switching) visible.preview = undefined;
			visible.switching = switching;
		},
		setChatPreview: preview => {
			visible.preview = preview;
			previewed.resolve(preview);
		},
		setStatus: status => {
			visible.status = status;
		},
		setDialog: dialog => {
			visible.dialog = dialog;
		},
		setTabSendResult: (tabId, error) => visible.sendResults.push({ tabId, error }),
		setProjectOpenError: () => {},
		setSettingsStatus: () => {},
		setProviderLogin: () => {},
		setSessionStatus: () => {},
		setPane: () => {},
		setTerminal: () => {},
		setContextUsage: () => {},
		setContextPage: () => {},
		setContextBody: () => {},
		setExtensions: () => {},
		setBrowser: () => {},
		setBrowserFrame: () => {},
		setPairing: () => {},
		setWorktrees: () => {},
		setServer: () => {},
		setAutomationsDashboard: snapshot => {
			visible.automations = snapshot;
		},
		setSessionSearch: () => {},
		turnFinished: () => {},
		heartbeat: () => {},
		close: () => {},
	};
	const sessions: SessionDriver[] = [];
	const argv = ["--offline", "--session-dir", "/sessions", "original CLI prompt"];
	if (noSession) argv.push("--no-session");
	const window = new DesktopWindowSessions(
		{ cwd: projectA, argv, args: { ...parseArgs(argv), mode: "desktop" } },
		view,
		() => {},
		(launch, post, exited): DesktopSessionPort => {
			const exit = Promise.withResolvers<number>();
			const driver: SessionDriver = {
				launch,
				post,
				actions: [],
				shutdowns: 0,
				finish(code) {
					exit.resolve(code);
					exited(code);
				},
			};
			sessions.push(driver);
			return {
				dispatch: action => driver.actions.push(action),
				shutdown: () => {
					driver.shutdowns++;
					if (!driver.holdExit) exit.resolve(0);
				},
				exited: exit.promise,
				terminate: () => exit.resolve(1),
			};
		},
	);
	window.start();
	const a = sessions[0];
	a.post({ type: "publish", method: "setWorkspace", args: [workspace(projectA, "Alpha", fileA)] });
	a.post({ type: "ready" });
	const tabA = visible.tabs[0].id;
	return { window, visible, sessions, a, tabA, previewed: previewed.promise };
}

async function openSecond({ window, a, sessions, tabA }: WindowFixture): Promise<SessionDriver> {
	await window.handle({ kind: "new", tabId: tabA, value: projectB, answers: { worktree: "false" } });
	const request = a.actions.at(-1)!;
	a.post({ type: "new-prepared", requestId: request.answers.requestId, cwd: projectB });
	return sessions[1];
}

function row(text: string): DesktopRow {
	return { kind: "assistant", label: "Assistant", text };
}

describe("Desktop parallel sessions", () => {
	it("shows the saved branch while the worker starts, then switches back to the live chat", async () => {
		using dir = TempDir.createSync("@omp-desktop-preview-");
		const cwd = dir.path();
		const file = path.join(cwd, "chat.jsonl");
		const sessionId = "stored-session";
		const timestamp = new Date(0).toISOString();
		const entries: FileEntry[] = [
			{ type: "session", version: CURRENT_SESSION_VERSION, id: sessionId, cwd, timestamp },
			{
				type: "message",
				id: "selected",
				parentId: null,
				timestamp,
				message: { role: "user", content: "Saved active branch", timestamp: 0 },
			},
			{
				type: "message",
				id: "abandoned",
				parentId: null,
				activeLeafId: "selected",
				timestamp,
				message: { role: "user", content: "Not the active branch", timestamp: 0 },
			},
		];
		await Bun.write(file, `${entries.map(entry => JSON.stringify(entry)).join("\n")}\n`);
		const { window, visible, a, tabA, sessions, previewed } = testWindow();
		try {
			const target = { ...workspace(cwd, "Saved chat", file), sessionId };
			a.post({
				type: "publish",
				method: "setWorkspace",
				args: [
					{
						...workspace(projectA, "Alpha", fileA),
						sessions: [
							{
								id: file,
								sessionId,
								label: target.title,
								group: "Today",
								projectPath: cwd,
								archived: false,
								pinned: false,
							},
						],
					},
				],
			});
			await window.handle({ kind: "resume", tabId: tabA, value: file, answers: {} });
			const b = sessions[1];
			expect(b.launch.args.resume).toBe(file);
			expect((await previewed).rows.map(r => r.text)).toEqual(["Saved active branch"]);
			expect(visible.workspace?.tabId).toBe(tabA);

			a.post({ type: "publish", method: "setRows", args: [[row("Alpha finished while opening")]] });
			b.post({ type: "publish", method: "setWorkspace", args: [target] });
			b.post({ type: "publish", method: "setRows", args: [[row("Live transcript from the selected worker")]] });
			b.post({ type: "ready" });
			expect(visible.preview).toBeUndefined();
			expect(visible.rows.map(r => r.text)).toEqual(["Live transcript from the selected worker"]);

			await window.handle({ kind: "select-tab", tabId: visible.tabs[1].id, value: tabA, answers: {} });
			expect(sessions).toHaveLength(2);
			expect(visible.rows.map(r => r.text)).toEqual(["Alpha finished while opening"]);
		} finally {
			await window.close();
		}
	});

	it("leaves a pending saved chat for an open tab and ignores the cancelled worker's late ready event", async () => {
		using dir = TempDir.createSync("@omp-desktop-cancel-");
		const cwd = dir.path();
		const file = path.join(cwd, "chat.jsonl");
		const sessionId = "saved";
		const header: FileEntry = {
			type: "session",
			version: CURRENT_SESSION_VERSION,
			id: sessionId,
			cwd,
			timestamp: new Date(0).toISOString(),
		};
		await Bun.write(file, `${JSON.stringify(header)}\n`);
		const fixture = testWindow();
		const { window, visible, a, tabA, sessions } = fixture;
		const saved = {
			id: file,
			sessionId,
			label: "Saved chat",
			group: "Today",
			projectPath: cwd,
			archived: false,
			pinned: false,
		};
		try {
			a.post({ type: "publish", method: "setBusy", args: [true] });
			a.post({ type: "publish", method: "setRows", args: [[row("Alpha is still running")]] });
			a.post({
				type: "publish",
				method: "setWorkspace",
				args: [{ ...workspace(projectA, "Alpha", fileA), sessions: [saved] }],
			});
			const b = await openSecond(fixture);
			b.post({
				type: "publish",
				method: "setWorkspace",
				args: [{ ...workspace(projectB, "Beta"), sessions: [saved] }],
			});
			b.post({ type: "ready" });
			const tabB = visible.tabs[1].id;
			await window.handle({ kind: "resume", tabId: tabB, value: file, answers: {} });
			const pending = sessions[2];
			pending.holdExit = true;
			await window.handle({ kind: "select-tab", tabId: tabB, value: tabA, answers: {} });
			expect(visible.switching).toBe(false);
			expect(visible.rows).toEqual([row("Alpha is still running")]);
			expect(visible.busy).toBe(true);
			expect(a.shutdowns + b.shutdowns).toBe(0);
			expect(pending.shutdowns).toBe(1);

			const reopening = window.handle({ kind: "resume", tabId: tabA, value: file, answers: {} });
			pending.post({
				type: "publish",
				method: "setWorkspace",
				args: [{ ...workspace(cwd, "Old restore", file), sessionId }],
			});
			pending.post({ type: "ready" });
			expect(visible.workspace?.tabId).toBe(tabA);
			pending.finish(0);
			await reopening;
			expect(sessions[3]?.launch.args.resume).toBe(file);
			await window.handle({ kind: "cancel-resume", tabId: tabA, value: "", answers: {} });
			expect(visible.switching).toBe(false);
			expect(visible.tabs.map(tab => tab.id)).toEqual([tabA, tabB]);
		} finally {
			sessions[2]?.finish(0);
			await window.close();
		}
	});

	it("keeps saved worktree history in order while the newly opened chat indexes it", async () => {
		const fixture = testWindow();
		const { window, visible, a } = fixture;
		const saved = [
			{
				id: `${projectB}/latest.jsonl`,
				sessionId: "latest",
				label: "Latest chat",
				group: "Today",
				projectPath: projectB,
				archived: false,
				pinned: false,
			},
			{
				id: `${projectB}/older.jsonl`,
				sessionId: "older",
				label: "Older chat",
				group: "Today",
				projectPath: projectB,
				archived: false,
				pinned: false,
			},
		];
		try {
			a.post({
				type: "publish",
				method: "setWorkspace",
				args: [
					{
						...workspace(projectA, "Alpha", fileA),
						sessions: saved,
						projects: [
							{ path: projectA, label: "Alpha" },
							{ path: projectB, label: "Beta worktree" },
						],
					},
				],
			});
			const b = await openSecond(fixture);
			const opening = { ...workspace(projectB, "Beta"), projectsLoading: true };
			b.post({ type: "publish", method: "setWorkspace", args: [opening] });
			b.post({ type: "ready" });
			expect(visible.workspace?.projectPath).toBe(projectB);
			expect(visible.workspace?.sessions.map(({ id }) => id)).toEqual(saved.map(({ id }) => id));
			expect(visible.workspace?.projects.map(({ path }) => path)).toEqual([projectA, projectB]);

			b.post({ type: "publish", method: "setWorkspace", args: [{ ...opening, sessions: saved.slice(0, 1) }] });
			expect(visible.workspace?.sessions.map(({ id }) => id)).toEqual(saved.map(({ id }) => id));
			b.post({
				type: "publish",
				method: "setWorkspace",
				args: [{ ...opening, projectsLoading: false, sessions: saved.slice(1) }],
			});
			expect(visible.workspace?.sessions.map(({ id }) => id)).toEqual([saved[1].id]);
		} finally {
			await window.close();
		}
	});

	it("keeps both project runs alive and replays only the selected transcript", async () => {
		const fixture = testWindow();
		const { window, visible, a, tabA, sessions } = fixture;
		try {
			a.post({ type: "publish", method: "setBusy", args: [true] });
			a.post({ type: "publish", method: "setRow", args: [0, row("Alpha starts")] });
			const b = await openSecond(fixture);
			expect(visible.rows).toEqual([row("Alpha starts")]);
			expect(b.launch.cwd).toBe(projectB);
			expect(b.launch.args.messages).toEqual([]);
			expect(b.launch.args.sessionDir).toBe("/sessions");
			b.post({ type: "publish", method: "setWorkspace", args: [workspace(projectB, "Beta")] });
			b.post({ type: "ready" });
			const tabB = visible.tabs[1].id;
			await window.handle({ kind: "send", tabId: tabB, value: "Run Beta", answers: {} });
			b.post({ type: "publish", method: "setBusy", args: [true] });
			b.post({ type: "publish", method: "setRow", args: [0, row("Beta starts")] });
			a.post({ type: "publish", method: "setRow", args: [0, row("Alpha finishes offscreen")] });
			a.post({ type: "publish", method: "setBusy", args: [false] });
			expect(visible.rows).toEqual([row("Beta starts")]);
			expect(visible.tabs[0].unread).toBe(true);
			await window.handle({ kind: "resume", tabId: tabB, value: fileA, answers: {} });
			expect(sessions).toHaveLength(2);
			expect(visible.workspace?.projectPath).toBe(projectA);
			expect(visible.rows).toEqual([row("Alpha finishes offscreen")]);
			expect(visible.busy).toBe(false);
			expect(visible.tabs.map(tab => [tab.id, tab.busy, tab.unread])).toEqual([
				[tabA, false, false],
				[tabB, true, false],
			]);
			await window.handle({ kind: "select-tab", tabId: tabA, value: tabB, answers: {} });
			await window.handle({ kind: "stop", tabId: tabB, value: "", answers: {} });
			expect(
				b.actions.filter(action => action.kind === "send" || action.kind === "stop").map(action => action.kind),
			).toEqual(["send", "stop"]);
			expect(a.actions.some(action => action.kind === "stop" || action.kind === "quit")).toBe(false);
		} finally {
			await window.close();
		}
		expect(sessions.map(session => session.shutdowns)).toEqual([1, 1]);
	});

	it("reopens the original saved chat rather than creating a new session or taking a replaced file", async () => {
		const fixture = testWindow();
		const { window, visible, a, tabA, sessions } = fixture;
		try {
			const b = await openSecond(fixture);
			b.post({ type: "publish", method: "setWorkspace", args: [workspace(projectB, "Beta")] });
			b.post({ type: "ready" });
			const tabB = visible.tabs[1].id;
			await window.handle({ kind: "close-tab", tabId: tabB, value: tabA, answers: {} });
			expect(a.shutdowns).toBe(1);
			expect(visible.tabs.map(tab => tab.id)).toEqual([tabB]);
			expect(visible.closedTabs.map(tab => tab.sessionFile)).toEqual([fileA]);

			const reopen = () => window.handle({ kind: "reopen-tab", tabId: tabB, value: "", answers: {} });
			await reopen();
			const wrong = sessions[2];
			expect(wrong.launch.args.resume).toBe(fileA);
			wrong.post({
				type: "publish",
				method: "setWorkspace",
				args: [{ ...workspace(projectA, "Replacement", fileA), sessionId: "wrong" }],
			});
			wrong.post({ type: "ready" });
			expect(visible.workspace?.tabId).toBe(tabB);
			expect(visible.status).toContain("original session is no longer");
			expect(visible.closedTabs.map(tab => tab.id)).toEqual([tabA]);

			await reopen();
			const restored = sessions[3];
			restored.post({ type: "publish", method: "setWorkspace", args: [workspace(projectA, "Alpha", fileA)] });
			restored.post({ type: "publish", method: "setRows", args: [[row("Alpha persisted transcript")]] });
			restored.post({ type: "ready" });
			expect(visible.workspace?.tabId).toBe(tabA);
			expect(visible.rows).toEqual([row("Alpha persisted transcript")]);
			expect(visible.closedTabs).toEqual([]);
			expect(b.shutdowns).toBe(0);
		} finally {
			await window.close();
		}
	});

	it("does not open a stale fork picker or scroll the foreground when another tab responds", async () => {
		const fixture = testWindow();
		const { window, visible, a } = fixture;
		try {
			const b = await openSecond(fixture);
			b.post({ type: "publish", method: "setWorkspace", args: [workspace(projectB, "Beta")] });
			b.post({ type: "ready" });
			const beta = { requestId: "2", prompts: [{ id: "beta-prompt", label: "Beta question" }] };
			b.post({ type: "publish", method: "setPromptHistory", args: [beta] });
			b.post({ type: "publish", method: "revealPrompt", args: ["prompt:beta-prompt"] });
			a.post({
				type: "publish",
				method: "setPromptHistory",
				args: [{ prompts: [{ id: "alpha", label: "Alpha" }] }],
			});
			a.post({ type: "publish", method: "revealPrompt", args: ["prompt:alpha"] });
			expect(visible.promptHistory).toEqual(beta);
			expect(visible.revealedPrompt).toBe("prompt:beta-prompt");
		} finally {
			await window.close();
		}
	});

	it("delivers a side answer to its owning tab when another chat is selected", async () => {
		const fixture = testWindow();
		const { window, visible, a, tabA } = fixture;
		try {
			await window.handle({ kind: "btw-ask", tabId: tabA, value: "What did Alpha decide?", answers: {} });
			expect(a.actions.at(-1)?.kind).toBe("btw-ask");
			const b = await openSecond(fixture);
			b.post({ type: "publish", method: "setWorkspace", args: [workspace(projectB, "Beta")] });
			b.post({ type: "ready" });
			b.post({ type: "publish", method: "setRows", args: [[row("Beta transcript")]] });
			const update = { kind: "delta", topicId: "alpha-side", text: "Alpha's decision" } as const;
			a.post({ type: "publish", method: "updateSideQuestions", args: [update] });
			expect(visible.sideUpdates).toEqual([{ tabId: tabA, update }]);
			expect(visible.rows).toEqual([row("Beta transcript")]);
			expect(a.shutdowns).toBe(0);
		} finally {
			await window.close();
		}
	});

	it("keeps background dialogs and an in-flight send receipt on their originating tabs", async () => {
		const fixture = testWindow();
		const { window, visible, a, tabA } = fixture;
		try {
			await window.handle({ kind: "send", tabId: tabA, value: "Run Alpha", answers: {} });
			const b = await openSecond(fixture);
			b.post({ type: "publish", method: "setWorkspace", args: [workspace(projectB, "Beta")] });
			b.post({ type: "ready" });
			const tabB = visible.tabs[1].id;
			const alphaQuestion = { id: "question-alpha", title: "Approve Alpha?", fields: [] };
			const betaQuestion = { id: "question-beta", title: "Choose Beta", fields: [] };
			b.post({ type: "publish", method: "setDialog", args: [betaQuestion] });
			a.post({ type: "publish", method: "setSendResult", args: [""] });
			a.post({ type: "publish", method: "setDialog", args: [alphaQuestion] });
			expect(visible.dialog).toEqual(betaQuestion);
			expect(visible.sendResults).toEqual([{ tabId: tabA, error: "" }]);
			expect(visible.tabs.map(tab => tab.waiting)).toEqual([true, true]);
			await window.handle({ kind: "select-tab", tabId: tabB, value: tabA, answers: {} });
			expect(visible.dialog).toEqual(alphaQuestion);
			await window.handle({ kind: "answer", tabId: tabA, value: alphaQuestion.id, answers: { choice: "once" } });
			expect(a.actions.at(-1)?.value).toBe(alphaQuestion.id);
			expect(b.actions.some(action => action.kind === "answer")).toBe(false);
			a.post({ type: "publish", method: "setDialog", args: [null] });
			await window.handle({ kind: "select-tab", tabId: tabA, value: tabB, answers: {} });
			expect(visible.dialog).toEqual(betaQuestion);
			expect(visible.tabs.map(tab => tab.waiting)).toEqual([false, true]);
		} finally {
			await window.close();
		}
	});

	it("leaves the outgoing run selected if opening a second project fails", async () => {
		const fixture = testWindow();
		const { window, visible, a, tabA } = fixture;
		try {
			a.post({ type: "publish", method: "setBusy", args: [true] });
			const b = await openSecond(fixture);
			b.finish(1);
			expect(visible.workspace?.tabId).toBe(tabA);
			expect(visible.busy).toBe(true);
			expect(visible.switching).toBe(false);
			expect(visible.status).toContain("Could not start a new session");
			await window.handle({ kind: "stop", tabId: tabA, value: "", answers: {} });
			expect(a.actions.at(-1)?.kind).toBe("stop");
		} finally {
			await window.close();
		}
	});

	it("routes a selected prompt fork into a new worker while the source tab stays live", async () => {
		const fixture = testWindow();
		const { window, visible, a, tabA, sessions } = fixture;
		try {
			await window.handle({ kind: "session-fork", tabId: tabA, value: fileA, answers: { entryId: "prompt-2" } });
			expect(sessions).toHaveLength(2);
			const fork = sessions[1]!;
			expect(fork.launch.cwd).toBe(projectA);
			expect(fork.launch.args.fork).toBe(fileA);
			expect(fork.launch.args.resume).toBeUndefined();
			expect(fork.launch.fresh).toBe(false);
			expect(fork.launch.forkThroughEntryId).toBe("prompt-2");
			fork.post({
				type: "publish",
				method: "setWorkspace",
				args: [workspace(projectA, "Alpha fork", `${projectA}/alpha-fork.jsonl`)],
			});
			fork.post({ type: "ready" });
			expect(visible.tabs.map(tab => tab.id)).toContain(tabA);
			expect(a.shutdowns).toBe(0);
			await window.handle({ kind: "send", tabId: tabA, value: "still mounted", answers: {} });
			expect(a.actions.at(-1)).toMatchObject({ kind: "send", value: "still mounted" });
		} finally {
			await window.close();
		}
	});

	it("still opens a whole-session fork when no prompt is selected", async () => {
		const fixture = testWindow();
		const { window, sessions } = fixture;
		try {
			await window.handle({ kind: "session-fork", tabId: fixture.tabA, value: fileA, answers: {} });
			expect(sessions).toHaveLength(2);
			expect(sessions[1]!.launch.args.fork).toBe(fileA);
			expect(sessions[1]!.launch.forkThroughEntryId).toBeUndefined();
		} finally {
			await window.close();
		}
	});

	it("refuses an empty, busy, or non-current fork point without spawning a worker", async () => {
		const fixture = testWindow();
		const { window, visible, a, tabA, sessions } = fixture;
		try {
			await window.handle({ kind: "session-fork", tabId: tabA, value: fileA, answers: { entryId: "  " } });
			expect(sessions).toHaveLength(1);
			expect(visible.status).toContain("Select a prompt to fork from.");
			expect(visible.workspace?.tabId).toBe(tabA);

			a.post({ type: "publish", method: "setBusy", args: [true] });
			await window.handle({ kind: "session-fork", tabId: tabA, value: fileA, answers: { entryId: "prompt-2" } });
			expect(sessions).toHaveLength(1);
			expect(visible.status).toContain("Wait for this session to finish first.");

			a.post({ type: "publish", method: "setBusy", args: [false] });
			await window.handle({
				kind: "session-fork",
				tabId: tabA,
				value: `${projectA}/other.jsonl`,
				answers: { entryId: "prompt-2" },
			});
			expect(sessions).toHaveLength(1);
			expect(visible.status).toContain("Open a saved session before forking it.");
			expect(visible.switching).toBe(false);
		} finally {
			await window.close();
		}
	});

	it("manages an offscreen schedule without selecting its chat", async () => {
		const fixture = testWindow(true);
		const { window, visible, a, tabA } = fixture;
		try {
			const b = await openSecond(fixture);
			b.post({ type: "publish", method: "setWorkspace", args: [workspace(projectB, "Beta")] });
			b.post({ type: "ready" });
			const tabB = visible.workspace?.tabId;
			await window.handle({ kind: "automations-open", tabId: tabB, value: "", answers: {} });
			const prompt = { id: 1, text: "Analyze Alpha", due: "Tomorrow", dueAt: 42, paused: false };
			const sessionId = `${projectA}/session`;
			a.post({ type: "publish", method: "setAutomationSchedule", args: [sessionId, true, [prompt]] });
			expect(visible.automations?.rows).toMatchObject([{ title: "Alpha", text: "Analyze Alpha", open: true }]);
			await window.handle({
				kind: "automation-change",
				tabId: tabB,
				value: "1",
				answers: { requestId: "pause-alpha", target: tabA, operation: "pause", sessionId },
			});
			expect(a.actions.at(-1)?.answers.operation).toBe("pause");
			expect(b.actions.some(action => action.kind === "automation-change")).toBe(false);
			a.post({
				type: "publish",
				method: "setAutomationSchedule",
				args: [sessionId, true, [{ ...prompt, paused: true }]],
			});
			a.post({ type: "publish", method: "setAutomationResult", args: ["pause-alpha", ""] });
			expect(visible.automations?.rows[0].paused).toBe(true);
			expect(visible.automations?.requestId).toBe("pause-alpha");
			expect(visible.workspace?.tabId).toBe(tabB);
		} finally {
			await window.close();
		}
	});

	it("does not open a session link to a server absent from the profile", async () => {
		const { window, visible, sessions, tabA } = testWindow();
		try {
			await window.handle({
				kind: "session-open-link",
				tabId: tabA,
				value: "omp://session/abc?server=unknown",
				answers: {},
			});
			expect(visible.status).toContain("Add unknown to Settings");
			expect(visible.workspace?.tabId).toBe(tabA);
			expect(sessions).toHaveLength(1);
		} finally {
			await window.close();
		}
	});
});
