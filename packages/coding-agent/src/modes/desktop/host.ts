/**
 * The desktop host: the same `AgentSession` the TUI drives, rendered by the
 * native window and driven by its gestures. It owns the session subscription,
 * the extension UI context and shutdown; it never opens a second process or a
 * client connection.
 */
import type { Model } from "@oh-my-pi/pi-ai";
import type { ImageContent } from "@oh-my-pi/pi-ai";
import { logger } from "@oh-my-pi/pi-utils";
import type { Args } from "../../cli/args";
import type { ModelRegistry } from "../../config/model-registry";
import { Settings } from "../../config/settings";
import { setCfgApprovalHost } from "../../internal-urls/cfg-protocol";
import type { ExtensionUIContext } from "../../extensibility/extensions/types";
import type { AgentSession } from "../../session/agent-session";
import type { AgentSessionEvent } from "../../session/agent-session-events";
import { SessionManager } from "../../session/session-manager";
import { initializeExtensions } from "../runtime-init";
import type { DesktopAction, DesktopChoice, DesktopRow } from "./binding";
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
	let sessions: DesktopChoice[] = [];

	const modelKey = (model: Model): string => `${model.provider}/${model.id}`;
	const refreshWorkspace = async (reloadSessions = false): Promise<void> => {
		if (closed) return;
		const models = options.modelRegistry.getAvailable().map(model => ({
			id: modelKey(model),
			label: modelKey(model),
		}));
		if (reloadSessions) sessions = await listRecentSessions(session, options.parsedArgs, options.settings);
		if (closed) return;
		const current = session.model ? modelKey(session.model) : "";
		const name = session.sessionManager.getSessionName()?.trim() || "New session";
		binding.setWorkspace(name, current, sessions, models);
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
				void refreshWorkspace();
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
					transcript.hydrate(session.agent.state.messages);
					await refreshWorkspace(true);
					return;
				}
				case "resume": {
					const switched = await session.switchSession(action.value);
					if (!switched) {
						binding.setStatus("Session switch was cancelled.");
						return;
					}
					transcript.hydrate(session.agent.state.messages);
					await refreshWorkspace(true);
					return;
				}
				case "model": {
					const model = options.modelRegistry
						.getAvailable()
						.find(candidate => modelKey(candidate) === action.value);
					if (!model) {
						binding.setStatus(`Model ${action.value} is not available.`);
						return;
					}
					await session.setModelTemporary(model);
					await refreshWorkspace();
					return;
				}
				case "send": {
					const text = action.value.trim();
					if (text.length === 0) return;
					transcript.addUser(text);
					await session.prompt(text);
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
	await refreshWorkspace(true);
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
					if (result.cancelled === false) {
						transcript.hydrate(session.agent.state.messages);
						await refreshWorkspace(true);
					}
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

async function listRecentSessions(
	session: AgentSession,
	parsedArgs: Args,
	settings: Settings,
): Promise<DesktopChoice[]> {
	try {
		const listing = await SessionManager.listForPicker(
			session.sessionManager.getCwd(),
			parsedArgs.sessionDir,
			undefined,
			"repo",
			settings,
		);
		return listing.sessions.slice(0, 40).map(info => ({
			id: info.path,
			label: info.title?.trim() || info.id,
		}));
	} catch (error) {
		logger.warn("Desktop could not list sessions", { error: errorMessage(error) });
		return [];
	}
}

function errorMessage(error: unknown): string {
	return error instanceof Error ? error.message : String(error);
}

// Referenced by the workspace snapshot type; kept exported for host tests.
export type { DesktopRow };
