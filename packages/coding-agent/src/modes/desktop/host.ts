/**
 * The desktop host: the same `AgentSession` the TUI drives, rendered by the
 * native window and driven by its gestures. It owns the session subscription,
 * the extension UI context and shutdown; it never opens a second process or a
 * client connection.
 */
import * as path from "node:path";
import type { ImageContent } from "@oh-my-pi/pi-ai";
import { repoForDisplay } from "@oh-my-pi/pi-natives/vcs";
import { logger } from "@oh-my-pi/pi-utils";
import type { Args } from "../../cli/args";
import type { ModelRegistry } from "../../config/model-registry";
import { formatModelStringWithRouting } from "../../config/model-resolver";
import { Settings } from "../../config/settings";
import { setCfgApprovalHost } from "../../internal-urls/cfg-protocol";
import type { ExtensionUIContext } from "../../extensibility/extensions/types";
import type { AgentSession } from "../../session/agent-session";
import type { AgentSessionEvent } from "../../session/agent-session-events";
import { SessionManager } from "../../session/session-manager";
import type { SessionInfo } from "../../session/session-listing";
import { initializeExtensions } from "../runtime-init";
import { formatProviderName } from "../view-model/chrome/format";
import type { DesktopAction, DesktopSession } from "./binding";
import { desktopBridge, setDesktopActionHandler } from "./bridge";
import { createDesktopUIContext, DesktopDialogQueue } from "./dialogs";
import { desktopClosed, notifyDesktopReady, requestDesktopClose, waitForDesktopClose } from "./lifecycle";
import { DesktopTranscript } from "./transcript";

/** What `runRootCommand` hands the desktop dispatcher. */
export interface DesktopModeOptions {
	session: AgentSession;
	setToolUIContext: (context: ExtensionUIContext, hasUI: boolean) => void;
	parsedArgs: Args;
	settings: Settings;
	modelRegistry: ModelRegistry;
	/** File/stdin context combined with the first positional message. */
	initialMessage?: string;
	initialImages?: ImageContent[];
	/** Positional messages left after startup prompt assembly. */
	messages: string[];
	/** Warnings collected before the window existed. */
	notices: string[];
	/** Deferred MCP discovery, model hydration and catalog work. */
	startDeferredWork?: () => void;
}

export async function runDesktopMode(options: DesktopModeOptions): Promise<void> {
	const binding = desktopBridge();
	const dialogs = new DesktopDialogQueue(binding);
	const ui = createDesktopUIContext(binding, dialogs);
	const { session } = options;
	const transcript = new DesktopTranscript(binding);
	let closed = false;
	const manager = session.sessionManager;
	const { parsedArgs, modelRegistry, settings } = options;
	let projectPath = manager.getCwd();
	let branch = "";
	let sessions: DesktopSession[] = [];
	let workspaceReady = false;
	let reloadVersion = 0;

	let startOnHome = parsedArgs.resume === true && !parsedArgs.noSession && !parsedArgs.fork;
	const publishWorkspace = (): void => {
		if (closed || !workspaceReady || manager.getCwd() !== projectPath) return;
		const model = session.model;
		binding.setWorkspace({
			title: manager.getSessionName()?.trim() || "New session",
			projectName: path.basename(projectPath) || projectPath,
			projectPath,
			branch,
			activeSessionId: manager.isSessionOnDisk() ? (manager.getSessionFile() ?? "") : "",
			modelId: model ? formatModelStringWithRouting(model) : "",
			modelLabel: model?.name || model?.id || "",
			modelProvider: model ? formatProviderName(model.provider) : "",
			effortId: session.configuredThinkingLevel() ?? "",
			startOnHome,
			efforts: session.getAvailableEffortSelectors().map(id => ({
				id,
				label: id[0].toUpperCase() + id.slice(1),
			})),
			sessions,
			models: modelRegistry.getAvailable().map(candidate => ({
				id: formatModelStringWithRouting(candidate),
				label: candidate.name || candidate.id,
				provider: formatProviderName(candidate.provider),
			})),
		});
		startOnHome = false;
	};

	const refreshWorkspace = async (): Promise<void> => {
		if (closed) return;
		const version = ++reloadVersion;
		const cwd = manager.getCwd();
		const [listing, currentBranch] = await Promise.all([
			listRecentSessions(cwd, parsedArgs, settings),
			readBranch(cwd),
		]);
		if (closed || version !== reloadVersion) return;
		sessions = projectSessions(listing.sessions);
		projectPath = cwd;
		branch = currentBranch;
		workspaceReady = true;
		publishWorkspace();
		void listing.complete.then(
			complete => {
				if (complete === listing.sessions || closed || version !== reloadVersion) return;
				sessions = projectSessions(complete);
				publishWorkspace();
			},
			error => logger.warn("Desktop could not finish listing sessions", { error: errorMessage(error) }),
		);
	};

	const syncSession = async (): Promise<void> => {
		if (closed) return;
		const cwd = manager.getCwd();
		if (cwd !== projectPath) {
			projectPath = cwd;
			branch = "";
			sessions = [];
		}
		publishWorkspace();
		transcript.hydrate(session.agent.state.messages);
		binding.setBusy(session.isStreaming);
		await refreshWorkspace();
	};

	const refreshAfterTurn = async (): Promise<void> => {
		const sessionId = manager.getSessionId();
		try {
			await manager.flush();
		} catch (error) {
			logger.warn("Desktop could not flush the session", { error: errorMessage(error) });
		}
		if (!closed && manager.getSessionId() === sessionId) await refreshWorkspace();
	};

	const stopForClose = (): void => {
		dialogs.shutdown();
		if (session.isStreaming) void session.abort({ reason: "user interrupt" }).catch(() => {});
	};
	desktopClosed.addEventListener("abort", stopForClose, { once: true });

	const onEvent = (event: AgentSessionEvent): void => {
		if (closed) return;
		switch (event.type) {
			case "agent_start":
				binding.setBusy(true);
				binding.setStatus("");
				break;
			case "agent_end":
				binding.setBusy(false);
				binding.setStatus("");
				transcript.hydrate(session.agent.state.messages);
				break;
			case "turn_end":
				if (!parsedArgs.noSession) void refreshAfterTurn();
				else void refreshWorkspace();
				break;
			case "notice":
				binding.setStatus(`${event.level}: ${event.message}`);
				break;
			case "auto_retry_start":
				binding.setStatus(`Retrying ${event.attempt}/${event.maxAttempts}…`);
				break;
			case "auto_retry_end":
				if (!event.success) binding.setStatus(`Retry failed: ${event.finalError ?? "unknown error"}`);
				break;
			case "model_changed":
			case "thinking_level_changed":
				publishWorkspace();
				break;
			case "queue_update": {
				const queued = event.steering.length + event.followUp.length;
				if (queued > 0) binding.setStatus(`${queued} message${queued === 1 ? "" : "s"} queued`);
				break;
			}
			default:
				break;
		}
		transcript.handle(event);
	};
	const unsubscribe = session.subscribe(onEvent);
	const unsubscribeName = manager.onSessionNameChanged(() => {
		publishWorkspace();
		if (manager.isSessionOnDisk()) void refreshWorkspace();
	});

	const handleAction = async (action: DesktopAction): Promise<void> => {
		if (closed) return;
		try {
			switch (action.kind) {
				case "answer":
				case "cancel":
				case "edit":
					dialogs.handle(action);
					return;
				case "quit":
					requestDesktopClose();
					return;
				case "stop":
					binding.setStatus("Stopping…");
					void session.abort({ reason: "user interrupt" }).catch(error => {
						binding.setStatus(`Stop failed: ${errorMessage(error)}`);
					});
					return;
				case "retry": {
					if (session.isStreaming) return;
					const retried = await session.retry();
					if (!retried) binding.setStatus("Nothing to retry.");
					return;
				}
				case "new": {
					const created = await session.newSession();
					if (!created) {
						binding.setStatus("New session was cancelled.");
						return;
					}
					await syncSession();
					return;
				}
				case "resume": {
					const switched = await session.switchSession(action.value);
					if (!switched) {
						binding.setStatus("Session switch was cancelled.");
						return;
					}
					await syncSession();
					return;
				}
				case "model": {
					const model = modelRegistry
						.getAvailable()
						.find(candidate => formatModelStringWithRouting(candidate) === action.value);
					if (!model) {
						binding.setStatus(`Model ${action.value} is not available.`);
						return;
					}
					await session.setModelTemporary(model);
					return;
				}
				case "effort": {
					const effort = session.getAvailableEffortSelectors().find(id => id === action.value);
					if (effort === undefined) {
						binding.setStatus(`Effort ${action.value} is not available for the current model.`);
						return;
					}
					session.setThinkingLevel(effort);
					return;
				}
				case "send": {
					const text = action.value.trim();
					if (text.length === 0) return;
					await session.prompt(text, { streamingBehavior: "steer" });
					return;
				}
				default:
					return;
			}
		} catch (error) {
			binding.setStatus(`Desktop action failed: ${errorMessage(error)}`);
		}
	};

	setDesktopActionHandler(action => {
		void handleAction(action);
	});

	options.setToolUIContext(ui, true);
	// cfg:// writes are process-global; subagents resolve through this host too.
	setCfgApprovalHost({
		approve: async (request, dialogOptions) => {
			const answer = await ui.approve?.(
				{
					full: `${request.path}: ${request.previous} → ${request.value}${request.save ? " (save)" : ""}`,
					compact: request.path,
					session: "Allow for this session",
				},
				{ signal: dialogOptions?.signal },
			);
			return answer === "once" || answer === "session" || answer === "deny" ? answer : "deny";
		},
		applied: () => {},
		persistentSettings: Settings.instance,
	});
	binding.setBusy(session.agent.state.isStreaming);
	transcript.hydrate(session.agent.state.messages);
	await refreshWorkspace();
	binding.setStatus(options.notices.at(-1) ?? "");
	notifyDesktopReady();

	try {
		if (!desktopClosed.aborted) {
			await initializeExtensions(session, {
				mode: "desktop",
				uiContext: ui,
				reportSendError: (_action, error) => binding.setStatus(`Extension send failed: ${error.message}`),
				reportRuntimeError: error => binding.setStatus(`Extension error (${error.event}): ${error.error}`),
				wrapSessionChange: async change => {
					const result = await change();
					if (result.cancelled === false) await syncSession();
					return result;
				},
			});
		}
		if (desktopClosed.aborted) return;
		options.startDeferredWork?.();
		await submitInitialPrompts(session, options, transcript);
		await waitForDesktopClose();
	} finally {
		closed = true;
		setCfgApprovalHost(null);
		desktopClosed.removeEventListener("abort", stopForClose);
		unsubscribe();
		unsubscribeName();
		transcript.close();
		dialogs.shutdown();
		try {
			await session.abort({ reason: "user interrupt" });
		} catch (error) {
			logger.debug("Desktop session abort during shutdown failed", { error: errorMessage(error) });
		}
		try {
			await session.dispose();
		} catch (error) {
			logger.debug("Desktop session dispose during shutdown failed", { error: errorMessage(error) });
		}
	}
}

async function submitInitialPrompts(
	session: AgentSession,
	options: DesktopModeOptions,
	transcript: DesktopTranscript,
): Promise<void> {
	const prompts = [...(options.initialMessage ? [options.initialMessage] : []), ...options.messages];
	for (const [index, prompt] of prompts.entries()) {
		if (desktopClosed.aborted) return;
		const text = prompt.trim();
		if (text.length === 0) continue;
		transcript.addUser(text);
		await session.prompt(
			text,
			index === 0 && options.initialImages?.length ? { images: options.initialImages } : undefined,
		);
	}
}

async function readBranch(cwd: string): Promise<string> {
	try {
		return (await repoForDisplay(cwd)?.label()) ?? "";
	} catch (error) {
		logger.debug("Desktop could not read the repository branch", { error: errorMessage(error) });
		return "";
	}
}

async function listRecentSessions(cwd: string, parsedArgs: Args, settings: Settings) {
	try {
		return await SessionManager.listForPicker(cwd, parsedArgs.sessionDir, undefined, "repo", settings);
	} catch (error) {
		logger.warn("Desktop could not list sessions", { error: errorMessage(error) });
		const sessions: SessionInfo[] = [];
		return { sessions, complete: Promise.resolve(sessions) };
	}
}

function projectSessions(sessions: readonly SessionInfo[]): DesktopSession[] {
	const today = new Date();
	today.setHours(0, 0, 0, 0);
	const yesterday = new Date(today);
	yesterday.setDate(yesterday.getDate() - 1);
	return sessions.slice(0, 40).map(info => ({
		id: info.path,
		label: info.title?.trim() || info.firstMessage.trim().split("\n", 1)[0].slice(0, 120) || info.id,
		group: info.modified >= today ? "Today" : info.modified >= yesterday ? "Yesterday" : "Older",
	}));
}

function errorMessage(error: unknown): string {
	return error instanceof Error ? error.message : String(error);
}
