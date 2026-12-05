import { directoryIsEnterable, errorMessage, logger, resolveEquivalentPath, setProjectDir } from "@oh-my-pi/pi-utils";
import { createNoOpUIContext } from "../extensibility/extensions/noop-ui-context";
import type { ExtensionUIContext } from "../extensibility/extensions/types";
import { DesktopAgentMode } from "../modes/desktop/agent-mode";
import { initializeExtensions } from "../modes/runtime-init";
import { createAgentSession } from "../sdk";
import type { AgentSession } from "./agent-session";
import { deliverAutomation } from "./automation-delivery";
import { AutomationStore } from "./automation-store";
import { SessionManager } from "./session-manager";
import { lastSessionTransfer } from "./session-transfer";

export async function runClosedChatAutomation(id: string): Promise<void> {
	using store = AutomationStore.openExisting();
	const job = store?.get(id);
	if (!store || !job || job.paused || job.next_at === null || job.next_at > Date.now() || job.run_token) return;
	let manager: SessionManager | undefined;
	let session: AgentSession | undefined;
	let token: string | undefined;
	let needsInput = false;
	let detail = "";
	try {
		if (!(await directoryIsEnterable(job.cwd)) || resolveEquivalentPath(job.cwd) !== job.cwd) {
			throw new Error("The project folder moved or is unavailable. Restore it before resuming.");
		}
		manager = await SessionManager.tryOpenForWrite(job.file, { sessionId: job.session_id, suppressBreadcrumb: true });
		if (!manager) return;
		const cwd = manager.getHeader()?.cwd;
		if (
			!cwd ||
			resolveEquivalentPath(cwd) !== job.cwd ||
			lastSessionTransfer(manager.getEntries())?.kind === "departed"
		) {
			throw new Error("The chat moved. Schedule a new automation in its current location.");
		}
		if (manager.getSessionFile() !== job.file) throw new Error("The saved chat path changed.");
		token = store.claim(job);
		if (!token) return;
		setProjectDir(job.cwd);
		const result = await createAgentSession({ cwd: job.cwd, sessionManager: manager, interactivePrompts: true });
		session = result.session;
		if (!session.model || result.modelFallbackMessage) {
			throw new Error(result.modelFallbackMessage || "Open the chat and select a model before the next run.");
		}
		const ui: ExtensionUIContext = {
			...createNoOpUIContext(() => false),
			select: async () => {
				needsInput = true;
				return undefined;
			},
			confirm: async () => {
				needsInput = true;
				return false;
			},
			input: async () => {
				needsInput = true;
				return undefined;
			},
			editor: async () => {
				needsInput = true;
				return undefined;
			},
			approve: async () => {
				needsInput = true;
				return "deny";
			},
			askDialog: async () => {
				needsInput = true;
				return undefined;
			},
			formDialog: async () => {
				needsInput = true;
				return undefined;
			},
		};
		result.setToolUIContext(ui, true);
		new DesktopAgentMode(
			session,
			{
				present: async () => {
					needsInput = true;
					throw new Error("Approve the plan in the open chat.");
				},
			},
			() => true,
			() => {},
		).restore();
		session.disableStopTimeTodoReminders();
		await initializeExtensions(session, {
			uiContext: ui,
			reportSendError: (action, error) =>
				logger.warn("Automation extension send failed", { action, error: error.message }),
			reportRuntimeError: error =>
				logger.warn("Automation extension failed", { event: error.event, error: error.error }),
			wrapSessionChange: async () => {
				throw new Error("Automations cannot switch chats.");
			},
		});
		await deliverAutomation(session, job);
	} catch (error) {
		detail = errorMessage(error);
		if (!token) store.blockTarget(job, detail);
	} finally {
		try {
			if (session) await session.dispose();
			else await manager?.close();
		} catch (error) {
			detail ||= errorMessage(error);
		} finally {
			if (token) {
				store.finish(
					id,
					token,
					needsInput ? "blocked" : detail ? "failed" : "completed",
					needsInput ? "The run needed an answer or approval. Open the chat to continue." : detail,
				);
			}
		}
	}
}
