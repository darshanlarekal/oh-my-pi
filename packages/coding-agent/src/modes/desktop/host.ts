/**
 * The desktop host: the same `AgentSession` the TUI drives, rendered by the
 * native window and driven by its gestures. It owns the session subscription,
 * the extension UI context and shutdown; it never opens a second process or a
 * client connection.
 */
import * as path from "node:path";
import type { ImageContent } from "@oh-my-pi/pi-ai";
import { repoForDisplay } from "@oh-my-pi/pi-natives/vcs";
import { logger, normalizePathForComparison, resolveEquivalentPath, setLogicalProjectDir } from "@oh-my-pi/pi-utils";
import type { Args } from "../../cli/args";
import type { ModelRegistry } from "../../config/model-registry";
import { formatModelStringWithRouting } from "../../config/model-resolver";
import { Settings } from "../../config/settings";
import { setCfgApprovalHost } from "../../internal-urls/cfg-protocol";
import type { ExtensionUIContext } from "../../extensibility/extensions/types";
import { rescopeSessionToCwd } from "../../session/cwd-rescope";
import type { AgentSession } from "../../session/agent-session";
import type { AgentSessionEvent } from "../../session/agent-session-events";
import { readSessionInfo } from "../../session/session-listing";
import { SessionManager } from "../../session/session-manager";
import { initializeExtensions } from "../runtime-init";
import { formatProviderName } from "../view-model/chrome/format";
import type { DesktopAction } from "./binding";
import { desktopBridge, setDesktopActionHandler } from "./bridge";
import { createDesktopUIContext, DesktopDialogQueue } from "./dialogs";
import { desktopClosed, notifyDesktopReady, requestDesktopClose, waitForDesktopClose } from "./lifecycle";
import { DesktopProjects, desktopTitle, openProjectPath } from "./projects";
import {
	applyDesktopPreference,
	readDesktopPreferences,
	readDesktopProjectPaths,
	rememberDesktopProject,
} from "./settings";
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
	const history = new DesktopProjects(!parsedArgs.noSession);
	const runtimeReady = Promise.withResolvers<void>();
	const sessionDir = parsedArgs.sessionDir ? path.resolve(parsedArgs.sessionDir) : undefined;
	const launchSessionId = manager.getSessionId();
	const pendingSessionReads = new Map<string, symbol>();
	let pendingSettings = Promise.resolve();
	let projectPath = manager.getCwd();
	let projectIdentity = resolveEquivalentPath(projectPath);
	let branch = "";
	let branchVersion = 0;
	let switching = false;
	let openedProject = "";

	let startOnHome = parsedArgs.resume === true && !parsedArgs.noSession && !parsedArgs.fork;
	const publishWorkspace = (committedSwitch = false): void => {
		if (closed || (switching && !committedSwitch) || manager.getCwd() !== projectPath) return;
		const model = session.model;
		const title = manager.getSessionName()?.trim();
		const projects = history.snapshot(projectIdentity, readDesktopProjectPaths(settings));
		binding.setWorkspace({
			title: title ? desktopTitle(title) : "New session",
			projectName: path.basename(projectIdentity) || projectIdentity,
			projectPath: projectIdentity,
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
			...projects,
			preferences: readDesktopPreferences(session.settings),
			openedProject,
			projectsLoading: history.loading,
			sessionSwitched: committedSwitch,
			models: modelRegistry.getAvailable().map(candidate => ({
				id: formatModelStringWithRouting(candidate),
				label: candidate.name || candidate.id,
				provider: formatProviderName(candidate.provider),
			})),
		});
		startOnHome = false;
		openedProject = "";
	};

	const loadHistory = async (): Promise<void> => {
		try {
			const listing = await SessionManager.listAllForPicker(undefined, sessionDir);
			if (closed) return;
			history.setListing(listing.sessions, true);
			publishWorkspace();
			const complete = await listing.complete;
			if (closed) return;
			history.setListing(complete, false);
		} catch (error) {
			logger.warn("Desktop could not list sessions", { error: errorMessage(error) });
			history.loading = false;
		}
		publishWorkspace();
	};

	const refreshBranch = async (): Promise<void> => {
		const version = ++branchVersion;
		const cwd = projectPath;
		const next = await readBranch(cwd);
		if (closed || version !== branchVersion || next === branch) return;
		branch = next;
		publishWorkspace();
	};

	const refreshSession = async (file: string | undefined): Promise<void> => {
		if (!file || closed || parsedArgs.noSession) return;
		const request = Symbol();
		pendingSessionReads.set(file, request);
		try {
			const info = await readSessionInfo(file);
			if (closed || pendingSessionReads.get(file) !== request) return;
			history.update(file, info);
			publishWorkspace();
		} finally {
			if (pendingSessionReads.get(file) === request) pendingSessionReads.delete(file);
		}
	};

	const refreshCurrentSession = async (): Promise<void> => {
		if (switching) return;
		if (parsedArgs.noSession) {
			publishWorkspace();
			return;
		}
		const sessionId = manager.getSessionId();
		const file = manager.getSessionFile();
		try {
			await manager.flush();
		} catch (error) {
			logger.warn("Desktop could not flush the session", { error: errorMessage(error) });
		}
		if (!closed && !switching && manager.getSessionId() === sessionId) {
			await refreshSession(manager.getSessionFile());
		} else {
			await refreshSession(file);
		}
	};

	const syncSession = (committedSwitch = false): void => {
		if (closed) return;
		const cwd = manager.getCwd();
		if (cwd !== projectPath) {
			projectPath = cwd;
			projectIdentity = resolveEquivalentPath(cwd);
			branch = "";
			void refreshBranch();
		}
		transcript.hydrate(session.agent.state.messages);
		binding.setBusy(session.isStreaming);
		publishWorkspace(committedSwitch);
		void refreshSession(manager.getSessionFile());
	};

	const writeSetting = <T>(write: () => Promise<T>): Promise<T> => {
		const pending = pendingSettings.then(write);
		pendingSettings = pending.then(
			() => {},
			() => {},
		);
		return pending;
	};

	const switchSession = async (action: DesktopAction): Promise<void> => {
		if (switching) return;
		switching = true;
		const previousId = manager.getSessionId();
		const previousFile = manager.getSessionFile();
		const isNew = action.kind === "new";
		const description = isNew ? "start a new session" : "resume the session";
		let committed = false;
		try {
			await runtimeReady.promise;
			if (closed || desktopClosed.aborted) return;
			if (session.isDisposed) throw new Error("The agent session has closed.");
			await pendingSettings;
			const previousCwd = manager.getCwd();
			const cwd = isNew && action.value ? await openProjectPath(action.value) : previousCwd;
			const migrating = normalizePathForComparison(cwd) !== normalizePathForComparison(previousCwd);
			if (!isNew && parsedArgs.noSession) throw new Error("Saved sessions are disabled by --no-session.");
			await session.settings.flush();
			await session.loadDeferredExtensions();
			if (closed || desktopClosed.aborted) return;

			const warnings: string[] = [];
			let scopeWarning: string | undefined;
			const applyCwd = async (target: string): Promise<void> => {
				scopeWarning = undefined;
				setLogicalProjectDir(target);
				scopeWarning = await rescopeSessionToCwd(session, session.settings, target, {
					restore: target === previousCwd,
				});
			};
			const switched = isNew
				? await session.newSession(
						migrating ? { cwd, sessionDir, onCwdChange: applyCwd } : sessionDir ? { sessionDir } : undefined,
					)
				: await session.switchSession(action.value, {
						requireExisting: true,
						onCwdChange: async target => {
							await applyCwd(target);
							return true;
						},
						onModelFallback: warning => warnings.push(warning),
					});
			if (!switched) {
				binding.setStatus(isNew ? "New session was cancelled." : "Session switch was cancelled.");
				return;
			}
			if (scopeWarning) warnings.push(scopeWarning);
			if (!isNew) {
				const recorded = manager.getRecordedCwd();
				const current = manager.getCwd();
				if (recorded && normalizePathForComparison(recorded) !== normalizePathForComparison(current)) {
					warnings.push(`Session directory ${recorded} is unavailable; continuing in ${current}.`);
				}
			}
			committed = true;
			syncSession(true);
			if (warnings.length > 0) binding.setStatus(warnings.join("\n"));
			else binding.setStatus("");
		} catch (error) {
			if (closed) return;
			const recovery = session.isDisposed ? " Close and reopen the workspace." : "";
			binding.setStatus(`Could not ${description}: ${errorMessage(error)}${recovery}`);
		} finally {
			switching = false;
			if (!closed) {
				binding.setSwitching(false);
				if (!committed) {
					// A failed scope change leaves the outgoing chat active. A later initialization
					// failure can occur after the new transcript is committed; show it without
					// treating the failed action as permission to submit a prompt.
					if (!session.isDisposed && manager.getSessionId() !== previousId) syncSession();
					else {
						binding.setBusy(session.isStreaming);
						publishWorkspace();
					}
				}
				if (previousFile !== manager.getSessionFile()) void refreshSession(previousFile);
			}
		}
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
				void refreshBranch();
				break;
			case "turn_end":
				void refreshCurrentSession();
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
		void refreshCurrentSession();
	});

	const handleAction = async (action: DesktopAction): Promise<void> => {
		if (closed) return;
		switch (action.kind) {
			case "answer":
			case "cancel":
			case "edit":
				dialogs.handle(action);
				return;
			case "quit":
				requestDesktopClose();
				return;
			case "new":
			case "resume":
				await switchSession(action);
				return;
			default:
				break;
		}
		await runtimeReady.promise;
		if (closed || desktopClosed.aborted || switching) return;
		if (session.isDisposed && action.kind !== "project-open") {
			binding.setStatus("Close and reopen the workspace to continue.");
			return;
		}
		try {
			switch (action.kind) {
				case "project-open": {
					try {
						openedProject = await writeSetting(async () => {
							const cwd = await openProjectPath(action.value);
							await rememberDesktopProject(settings, cwd);
							return cwd;
						});
						publishWorkspace();
					} catch (error) {
						if (!closed) binding.setProjectOpenError(errorMessage(error));
					}
					return;
				}
				case "setting": {
					binding.setSettingsStatus("");
					try {
						await writeSetting(() =>
							applyDesktopPreference(
								session.settings,
								session,
								modelRegistry,
								action.value,
								action.answers.value,
							),
						);
					} catch (error) {
						if (!closed) binding.setSettingsStatus(errorMessage(error));
					} finally {
						publishWorkspace();
					}
					return;
				}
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
	publishWorkspace();
	void refreshBranch();
	if (!parsedArgs.noSession) {
		void loadHistory();
		void refreshSession(manager.getSessionFile());
	}
	if (options.notices.length > 0) binding.setStatus(options.notices.join("\n"));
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
					if (result.cancelled === false) syncSession();
					return result;
				},
			});
		}
		runtimeReady.resolve();
		if (desktopClosed.aborted) return;
		options.startDeferredWork?.();
		const canSubmitInitial = () => !switching && manager.getSessionId() === launchSessionId;
		await submitInitialPrompts(session, options, transcript, canSubmitInitial);
		await waitForDesktopClose();
	} finally {
		closed = true;
		runtimeReady.resolve();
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
	canSubmit: () => boolean,
): Promise<void> {
	const prompts = [...(options.initialMessage ? [options.initialMessage] : []), ...options.messages];
	for (const [index, prompt] of prompts.entries()) {
		if (desktopClosed.aborted || !canSubmit()) return;
		const text = prompt.trim();
		if (text.length === 0) continue;
		transcript.addUser(text);
		try {
			await session.prompt(
				text,
				index === 0 && options.initialImages?.length ? { images: options.initialImages } : undefined,
			);
		} catch (error) {
			if (!desktopClosed.aborted && canSubmit()) throw error;
			return;
		}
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

function errorMessage(error: unknown): string {
	return error instanceof Error ? error.message : String(error);
}
