import { afterEach, expect, it } from "bun:test";
import * as path from "node:path";
import { resolveLocalUrlToPath } from "../src/internal-urls";
import { DesktopAgentMode } from "../src/modes/desktop/agent-mode";
import type { DialogOutcome, DialogRequest } from "../src/modes/desktop/dialogs";
import { WriteTool } from "../src/tools/write";
import { fileToolSession } from "./helpers/Ucodingagen26";
import { createAssistantMessage } from "./helpers/agent-session-setup";
import { createTestSession, disposeTestSessions } from "./helpers/t-agent-session-7";

const PLAN_URL = "local://review-ui-plan.md";
const PLAN_TEXT = "# Review UI\n\nConfirm the empty state before changing the picker.\n";
const approve: DialogOutcome = { kind: "submit", answers: { decision: "approve" } };

afterEach(disposeTestSessions);

function fixture(present: (request: DialogRequest) => Promise<DialogOutcome>) {
	const { session, sessionManager } = createTestSession({ sessionManager: "persisted" });
	const cwd = sessionManager.getCwd();
	const mode = new DesktopAgentMode(
		session,
		{ present },
		id => sessionManager.getSessionId() === id,
		() => {},
	);
	const write = new WriteTool(
		fileToolSession(cwd, {
			getPlanModeState: () => session.getPlanModeState(),
			getSessionId: () => sessionManager.getSessionId(),
			getArtifactsDir: () => sessionManager.getArtifactsDir(),
			getSessionFile: () => sessionManager.getSessionFile() ?? null,
		}),
	);
	return { session, sessionManager, mode, write, cwd };
}

it("allows plan artifacts but keeps project writes blocked until explicit approval", async () => {
	let decision: DialogOutcome = { kind: "cancel" };
	const { session, sessionManager, mode, write, cwd } = fixture(async request => {
		expect(request.fields.find(field => field.kind === "markdown")?.value).toBe(PLAN_TEXT);
		return decision;
	});
	mode.choose("plan");
	const projectWrite = { path: "implementation.txt", content: "The picker checks the empty state.\n" };
	await expect(write.execute("before-plan", projectWrite)).rejects.toThrow("working tree is read-only");
	await write.execute("create-plan", { path: PLAN_URL, content: PLAN_TEXT });
	const review = session.peekPlanProposalHandler()!;
	await review("review-ui");
	await expect(write.execute("cancelled-plan", projectWrite)).rejects.toThrow("working tree is read-only");
	decision = approve;
	await review("review-ui");
	await write.execute("approved-plan", projectWrite);
	expect(await Bun.file(path.join(cwd, projectWrite.path)).text()).toBe(projectWrite.content);
	expect(sessionManager.buildSessionContext()).toMatchObject({
		mode: "none",
		modeData: { approvedPlanFilePath: PLAN_URL },
	});
});

it("does not unlock project writes if the plan changed while open for review", async () => {
	const shown = Promise.withResolvers<DialogRequest>();
	const decision = Promise.withResolvers<DialogOutcome>();
	const { session, sessionManager, mode, write } = fixture(request => {
		shown.resolve(request);
		return decision.promise;
	});
	mode.choose("plan");
	await write.execute("create-plan", { path: PLAN_URL, content: PLAN_TEXT });
	const reviewing = session.peekPlanProposalHandler()!("review-ui");
	try {
		const request = await Promise.race([
			shown.promise,
			reviewing.then(() => {
				throw new Error("The proposal finished without displaying the plan.");
			}),
		]);
		expect(request.fields.find(field => field.kind === "markdown")?.value).toBe(PLAN_TEXT);
		await Bun.write(resolveLocalUrlToPath(PLAN_URL, sessionManager), `${PLAN_TEXT}\nDifferent implementation.\n`);
		decision.resolve(approve);
		await expect(reviewing).rejects.toThrow("plan changed while it was open");
		await expect(write.execute("blocked", { path: "blocked.txt", content: "must not land" })).rejects.toThrow(
			"working tree is read-only",
		);
	} finally {
		decision.resolve({ kind: "cancel" });
		await reviewing.catch(() => {});
	}
});

it("resumes the saved Plan mode without imposing it on a new chat", async () => {
	const { session, sessionManager, mode, write } = fixture(async () => ({ kind: "cancel" }));
	mode.choose("plan");
	sessionManager.appendMessage({ role: "user", content: "Plan the picker", timestamp: Date.now() });
	const model = session.model!;
	sessionManager.appendMessage({
		...createAssistantMessage("I will review the empty state first."),
		api: model.api,
		provider: model.provider,
		model: model.id,
	});
	await sessionManager.ensureOnDisk();
	await sessionManager.flush();
	const saved = sessionManager.getSessionFile()!;
	await expect(session.newSession()).resolves.toBe(true);
	mode.restore();
	const projectWrite = { path: "unrelated.txt", content: "This file belongs to the new chat." };
	await write.execute("new-chat", projectWrite);
	expect(await Bun.file(path.join(sessionManager.getCwd(), projectWrite.path)).text()).toBe(projectWrite.content);
	expect(await session.switchSession(saved, { requireExisting: true })).toBe(true);
	mode.restore();
	await expect(write.execute("resumed-chat", { ...projectWrite, content: "should not replace" })).rejects.toThrow(
		"working tree is read-only",
	);
});
