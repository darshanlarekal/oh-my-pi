import { afterEach, expect, it } from "bun:test";
import { Effort } from "@oh-my-pi/pi-ai";
import { getBundledModel } from "@oh-my-pi/pi-catalog/models";
import { DesktopAgentMode } from "../src/modes/desktop/agent-mode";
import { desktopBuiltin, executeDesktopBuiltin } from "../src/modes/desktop/slash";
import { createTestSession, disposeTestSessions } from "./helpers/t-agent-session-7";

afterEach(disposeTestSessions);

function fixture() {
	const { session, settings, sessionManager } = createTestSession();
	const plan = new DesktopAgentMode(
		session,
		{ present: async () => ({ kind: "cancel" }) },
		() => true,
		() => {},
	);
	const lines: string[] = [];
	let forked = false;
	const sideQuestions: string[] = [];
	const run = async (input: string, preparedText = input) => {
		const invocation = desktopBuiltin(input);
		if (!invocation) throw new Error(`No desktop command for ${input}`);
		return executeDesktopBuiltin(invocation, preparedText, {
			session,
			sessionManager,
			settings,
			cwd: sessionManager.getCwd(),
			plan,
			openFork: () => {
				forked = true;
			},
			askSideQuestion: async question => {
				sideQuestions.push(question);
			},
			output: line => {
				lines.push(line);
			},
			refreshCommands: () => {},
			reloadPlugins: async () => {},
		});
	};
	return { session, settings, run, lines, forked: () => forked, sideQuestions };
}

it("runs Advisor locally and never treats a nearby spelling as a command", async () => {
	const { settings, session, run, lines } = fixture();
	settings.setModelRole("advisor", "anthropic/claude-sonnet-4-5");
	expect(desktopBuiltin("/advispr on")).toBeUndefined();
	expect(await run("/advisor on")).toBe(true);
	expect(session.isAdvisorActive()).toBe(true);
	await run("/advisor status");
	expect(lines.at(-1)).toContain("Advisor is enabled");
	await run("/advisor off");
	expect(session.isAdvisorActive()).toBe(false);
});

it("cancels a pending Prewalk handoff without changing the planning model", async () => {
	const { session, run, lines } = fixture();
	const original = session.model?.id;
	const target = getBundledModel("anthropic", "claude-sonnet-4-6")!;
	session.armPrewalk(target, Effort.Medium);
	expect(session.getPrewalkState()?.target.id).toBe(target.id);
	expect(await run("/prewalk off")).toBe(true);
	expect(session.getPrewalkState()).toBeUndefined();
	expect(session.model?.id).toBe(original);
	expect(lines.at(-1)).toContain("canceled this session's pending handoff");
});

it("keeps Plan guards active for the residual prompt and forwards its attachments", async () => {
	const { session, run } = fixture();
	const prompt = "/plan Rework the picker\n[Image #1]";
	expect(await run("/plan Rework the picker", prompt)).toBe("Rework the picker\n[Image #1]");
	expect(session.getPlanModeState()?.enabled).toBe(true);
	expect(await run("/plan")).toBe(true);
	expect(session.getPlanModeState()).toBeUndefined();
});

it("opens fork history locally without forwarding a slash prompt or accepting terminal placement", async () => {
	const { run, forked } = fixture();
	await expect(run("/fork pane")).rejects.toThrow("does not take arguments");
	expect(forked()).toBe(false);
	expect(await run("/fork")).toBe(true);
	expect(forked()).toBe(true);
});

it("opens side history and consumes questions without sending them to the main chat", async () => {
	const { run, sideQuestions } = fixture();
	await expect(run("/btw Read this", "/btw Read this\n@/tmp/file")).rejects.toThrow("Remove the attachments");
	expect(await run("/btw")).toBe(true);
	expect(await run("/btw What did we decide?")).toBe(true);
	expect(sideQuestions).toEqual(["", "What did we decide?"]);
});
