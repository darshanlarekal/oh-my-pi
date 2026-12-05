import { resolveEquivalentPath } from "@oh-my-pi/pi-utils";
import type { AgentSession } from "./agent-session";
import type { AutomationRecord } from "./automation-store";

/** A scheduled turn is a normal user message, not an unattended slash command. */
export async function deliverAutomation(session: AgentSession, job: AutomationRecord): Promise<void> {
	const manager = session.sessionManager;
	const previous = session.getLastAssistantMessage();
	const costRefusal = session.costCapRefusal;
	await session.prompt(job.prompt, { userInitiated: true, expandPromptTemplates: false, throwOnDrop: true });
	await session.waitForIdle();
	await manager.flush();
	const file = manager.getSessionFile();
	if (manager.getSessionId() !== job.session_id || !file || resolveEquivalentPath(file) !== job.file) {
		throw new Error("The chat changed during the run.");
	}
	if (session.costCapRefusal !== costRefusal) throw new Error("The run reached the configured cost limit.");
	const last = session.getLastAssistantMessage();
	if (!last || last === previous) throw new Error("The run ended without a new assistant response.");
	if (last.stopReason === "error" || last.stopReason === "aborted") {
		throw new Error(last.errorMessage || "The automation did not finish.");
	}
}
