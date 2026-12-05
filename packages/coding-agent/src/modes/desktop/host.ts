/**
 * One desktop chat's runtime. A window can display a different chat without
 * replacing this session, its transcript subscription, or its extension UI.
 */
import * as path from "node:path";
import type { ImageContent } from "@oh-my-pi/pi-ai";
import { repoForDisplay } from "@oh-my-pi/pi-natives/vcs";
import { VERSION, logger, resolveEquivalentPath, sanitizeText } from "@oh-my-pi/pi-utils";
import { markdownFenceFor } from "@oh-my-pi/pi-utils/template";
import type { Args } from "../../cli/args";
import type { ModelRegistry } from "../../config/model-registry";
import { formatModelStringWithRouting } from "../../config/model-resolver";
import { Settings } from "../../config/settings";
import { clearPluginRootsAndCaches, resolveActiveProjectRegistryPath } from "../../discovery/helpers";
import { setCfgApprovalHost } from "../../internal-urls/cfg-protocol";
import type { ExtensionUIContext } from "../../extensibility/extensions/types";
import { getSkillSlashCommandName } from "../../extensibility/skills";
import { loadSlashCommands } from "../../extensibility/slash-commands";
import type { AgentSession } from "../../session/agent-session";
import type { AgentSessionEvent } from "../../session/agent-session-events";
import { normalizeAutomationCron } from "../../session/automation-cron";
import { deliverAutomation } from "../../session/automation-delivery";
import { listAutomationEvents, prepareAutomationEvent } from "../../session/automation-events";
import { ensureAutomationService } from "../../session/automation-service";
import { AutomationStore } from "../../session/automation-store";
import { readSessionInfo } from "../../session/session-listing";
import { SessionManager } from "../../session/session-manager";
import {
	canAutoCreateWorktree,
	createSessionWorktree,
	defaultSessionWorktreeBranch,
} from "../../session/session-worktree";
import { initializeExtensions } from "../runtime-init";
import { buildSkillCommandPrompt } from "../skill-command";
import { formatProviderName } from "../view-model/chrome/format";
import { DesktopAgentMode } from "./agent-mode";
import { changeDesktopAutomation, describeDesktopAutomations, resolveDesktopAutomationTiming } from "./automations";
import type { DesktopAction, DesktopContextUsage, DesktopProvider, DesktopTerminal } from "./binding";
import { desktopBridge, setDesktopActionHandler } from "./bridge";
import { readDesktopCompletion } from "./completion";
import {
	exportDesktopContext,
	readDesktopContextBody,
	readDesktopContextPage,
	readDesktopContextUsage,
} from "./context";
import { createDesktopUIContext, DesktopDialogQueue } from "./dialogs";
import { desktopClosed, notifyDesktopReady, waitForDesktopClose } from "./lifecycle";
import { exportDesktopSession } from "./export-session";
import { applyDesktopExtensionAction, readDesktopExtensions, watchDesktopExtensions } from "./extensions";
import {
	applyDesktopServerAction,
	applyDesktopWorktreeAction,
	readDesktopServer,
	readDesktopWorktrees,
} from "./maintenance";
import {
	applyDesktopModelFavorite,
	applyDesktopModelVisibility,
	isDesktopModelHidden,
	readDesktopModels,
} from "./models";
import { DesktopPairingController } from "./pairing";
import { DesktopProjects, desktopTitle, openProjectPath } from "./projects";
import { prepareDesktopPrompt } from "./prompt-input";
import { DesktopProviderLogin } from "./provider-login";
import { DesktopSessionLibrary } from "./session-library";
import { postDesktopPreparedNew } from "./session-wire";
import {
	applyDesktopBrowserPreference,
	applyDesktopPreference,
	applyDesktopProviderAction,
	readDesktopBrowserPreferences,
	readDesktopPreferences,
	readDesktopProjectPaths,
	readDesktopProviders,
	rememberDesktopProject,
} from "./settings";
import { SavedDesktopTerminal } from "./saved-terminal";
import { desktopBuiltin, executeDesktopBuiltin } from "./slash";
import { readDesktopSessionServers, writeDesktopSessionServers } from "./session-sources";
import { DesktopSideQuestions } from "./side-questions";
import { DesktopTerminalController } from "./terminal";
import { DesktopTranscript } from "./transcript";
import { readDesktopPane } from "./workspace";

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
	const library = new DesktopSessionLibrary(settings, session, history);
	const publishTerminal = (state: DesktopTerminal) => binding.setTerminal(state);
	const terminal = parsedArgs.noSession
		? new DesktopTerminalController(publishTerminal)
		: new SavedDesktopTerminal(
				publishTerminal,
				() => manager.getSessionId(),
				async () => {
					await manager.ensureOnDisk();
					publishWorkspace();
					void refreshCurrentSession();
				},
			);
	const scheduler = session.scheduledPrompts;
	const runtimeReady = Promise.withResolvers<void>();
	let ready = false;
	const sessionDir = parsedArgs.sessionDir ? path.resolve(parsedArgs.sessionDir) : undefined;
	const launchSessionId = manager.getSessionId();
	const pendingSessionReads = new Map<string, symbol>();
	let pendingSettings = Promise.resolve();
	let projectPath = manager.getCwd();
	let projectIdentity = resolveEquivalentPath(projectPath);
	let branch = "";
	let branchVersion = 0;
	let extensionTransitions = 0;
	let openedProject = "";
	let providers: DesktopProvider[] = [];
	let worktreesRequest = 0;
	let serverRequest = 0;
	let refreshingModels = false;
	let regeneratingTitle = false;
	let sideQuestionSessionId = launchSessionId;
	let contextUsage: DesktopContextUsage | undefined;
	let stopExtensionView: (() => void) | undefined;
	let pendingCompletion: AbortController | undefined;
	const providerLogin = new DesktopProviderLogin(session, login => {
		if (!closed && !desktopClosed.aborted) binding.setProviderLogin(login);
	});
	const skillPromptContext = {
		session,
		skillCommands: {
			get: (name: string) =>
				session.skillsSettings?.enableSkillCommands
					? session.skills.find(skill => getSkillSlashCommandName(skill) === name)
					: undefined,
		},
	};

	const publishContextUsage = (force = false): void => {
		if (closed || session.isDisposed) return;
		const next = readDesktopContextUsage(session);
		if (!force && contextUsage && next.used === contextUsage.used && next.limit === contextUsage.limit) return;
		contextUsage = next;
		binding.setContextUsage(next);
	};

	const sessionIsCurrent = (id: string): boolean =>
		!closed && !desktopClosed.aborted && !session.isDisposed && manager.getSessionId() === id;

	const canUseWindow = () => !closed && !desktopClosed.aborted;
	const sideQuestions = new DesktopSideQuestions(session, update => {
		if (canUseWindow()) binding.updateSideQuestions(update);
	});
	const pairing = new DesktopPairingController(
		{ session, sessionManager: manager, settings },
		snapshot => {
			if (canUseWindow()) binding.setPairing(snapshot);
		},
		() =>
			ready &&
			extensionTransitions === 0 &&
			sessionIsCurrent(manager.getSessionId()) &&
			!session.isSessionTransitioning,
	);

	const readProviders = (): DesktopProvider[] =>
		readDesktopProviders(session.settings, modelRegistry, session.sessionId, session.model?.provider);

	const closeExtensionView = (): void => {
		stopExtensionView?.();
		stopExtensionView = undefined;
	};

	const displayContext = () => {
		const saved = session.buildTranscriptSessionContext({
			includeMessageEntryIds: true,
			keepInFlightToolCalls: session.isStreaming,
		});
		return saved.messages.length > 0 ? saved : { messages: session.agent.state.messages, messageEntryIds: undefined };
	};

	/** Rebuild after the settled turn is persisted, never per token. */
	const reconcileTranscript = async (): Promise<void> => {
		const sessionId = manager.getSessionId();
		try {
			await session.settleInFlightMessagePersistence();
			if (sessionIsCurrent(sessionId) && !session.isStreaming) {
				const { messages, messageEntryIds } = displayContext();
				transcript.reconcile(messages, messageEntryIds);
			}
		} catch (error) {
			logger.warn("Desktop could not rebuild the transcript", { error: errorMessage(error) });
		}
	};

	let startOnHome = parsedArgs.resume === true && !parsedArgs.noSession && !parsedArgs.fork;
	const publishWorkspace = (committedSwitch = false): void => {
		if (closed || manager.getCwd() !== projectPath) return;
		const model = session.model;
		const title = manager.getSessionName()?.trim();
		const file = manager.isSessionOnDisk() ? (manager.getSessionFile() ?? "") : "";
		const projects = history.snapshot(projectIdentity, readDesktopProjectPaths(settings));
		const label = title
			? desktopTitle(title)
			: file
				? projects.sessions.find(row => row.id === file)?.label
				: undefined;
		binding.setWorkspace({
			title: label ?? "New session",
			projectName: path.basename(projectIdentity) || projectIdentity,
			projectPath: projectIdentity,
			branch,
			activeSessionId: file,
			sessionId: manager.getSessionId(),
			modelId: model ? formatModelStringWithRouting(model) : "",
			modelLabel: model?.name || model?.id || "",
			modelProvider: model ? formatProviderName(model.provider) : "",
			effortId: session.configuredThinkingLevel() ?? "",
			planAvailable: agentMode.available,
			planActive: agentMode.planning,
			startOnHome,
			efforts: session.getAvailableEffortSelectors().map(id => ({
				id,
				label: id[0].toUpperCase() + id.slice(1),
			})),
			...projects,
			sessionServers: readDesktopSessionServers(session.settings),
			preferences: readDesktopPreferences(session.settings),
			browserPreferences: readDesktopBrowserPreferences(session.settings),
			providers,
			version: VERSION,
			openedProject,
			projectsLoading: history.loading,
			sessionSwitched: committedSwitch,
			models: readDesktopModels(session.settings, modelRegistry),
		});
		startOnHome = false;
		openedProject = "";
	};
	const agentMode = new DesktopAgentMode(session, dialogs, sessionIsCurrent, () => publishWorkspace());

	const loadHistory = async (): Promise<void> => {
		try {
			const listing = await SessionManager.listAllForPicker(undefined, sessionDir);
			await library.load();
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
		if (!closed && manager.getSessionId() === sessionId) {
			await refreshSession(manager.getSessionFile());
		} else {
			await refreshSession(file);
		}
	};

	const syncSession = (committedSwitch = false): void => {
		if (closed) return;
		const cwd = manager.getCwd();
		if (committedSwitch || cwd !== projectPath) terminal.close();
		if (cwd !== projectPath) {
			projectPath = cwd;
			projectIdentity = resolveEquivalentPath(cwd);
			branch = "";
			void refreshBranch();
		}
		const { messages, messageEntryIds } = displayContext();
		transcript.hydrate(messages, messageEntryIds);
		binding.setBusy(session.isStreaming);
		if (providers.length > 0) providers = readProviders();
		publishWorkspace(committedSwitch);
		publishContextUsage(true);
		publishSchedule();
		if (committedSwitch) closeExtensionView();
		void refreshSession(manager.getSessionFile());
	};

	const serializeWrite = <T>(write: () => Promise<T>): Promise<T> => {
		const pending = pendingSettings.then(write);
		pendingSettings = pending.then(
			() => {},
			() => {},
		);
		return pending;
	};

	const openExtensionView = (action: DesktopAction): void => {
		closeExtensionView();
		const activeId = manager.getSessionId();
		const requestId = action.answers.requestId;
		let disposed = false;
		let reading = false;
		let dirty = false;
		const current = () => !disposed && sessionIsCurrent(activeId);
		const publish = async (toggle?: DesktopAction): Promise<void> => {
			dirty = true;
			if (reading || !current()) return;
			reading = true;
			try {
				while (dirty && current()) {
					dirty = false;
					const write = toggle;
					toggle = undefined;
					const next = write
						? await serializeWrite(() => {
								if (!sessionIsCurrent(activeId)) throw new Error("The active session changed.");
								return applyDesktopExtensionAction(session, write);
							})
						: await readDesktopExtensions(session, action);
					if (current()) binding.setExtensions(next);
				}
			} catch (error) {
				if (current()) binding.setExtensions({ requestId, rows: [], configPath: "", error: errorMessage(error) });
			} finally {
				reading = false;
			}
		};
		void publish(action.kind === "extensions-toggle" ? action : undefined);
		const unsubscribe = watchDesktopExtensions(session, () => void publish());
		stopExtensionView = () => {
			disposed = true;
			unsubscribe();
		};
	};

	const publishSchedule = (): void => {
		if (canUseWindow()) {
			binding.setAutomationSchedule(
				manager.getSessionId(),
				ready && Boolean(session.model) && !session.isDisposed,
				describeDesktopAutomations(scheduler.prompts),
			);
		}
	};
	const unsubscribeSchedule = scheduler.subscribe(publishSchedule);

	const syncScheduler = (): void => {
		if (ready && !closed && !desktopClosed.aborted && session.model && !session.isDisposed) {
			scheduler.start();
		} else {
			scheduler.stop();
		}
		publishSchedule();
	};

	const prepareNewTab = async (action: DesktopAction): Promise<void> => {
		const requestId = action.answers.requestId;
		let worktreePath: string | undefined;
		try {
			await pendingSettings;
			if (!canUseWindow()) return;
			let cwd = await openProjectPath(action.value || manager.getCwd());
			if (
				action.answers.worktree === "true" ||
				(action.answers.worktree !== "false" && readDesktopPreferences(session.settings).defaultWorktree)
			) {
				if (await canAutoCreateWorktree(cwd, session.settings)) {
					const worktree = await createSessionWorktree(
						cwd,
						session.settings,
						`${defaultSessionWorktreeBranch()}-${crypto.randomUUID().slice(0, 8)}`,
						{ keepChanges: false },
					);
					cwd = worktreePath = worktree.path;
				} else if (action.answers.worktree === "true") {
					throw new Error("Choose a primary Git checkout with at least one commit.");
				}
			}
			postDesktopPreparedNew({ requestId, cwd, worktreePath });
		} catch (error) {
			postDesktopPreparedNew({ requestId, worktreePath, error: errorMessage(error) });
		}
	};

	const stopForClose = (): void => {
		pendingCompletion?.abort();
		providerLogin.cancel();
		dialogs.shutdown();
		closeExtensionView();
		terminal.close();
		scheduler.stop();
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
			case "agent_end": {
				binding.setBusy(false);
				binding.setStatus("");
				void reconcileTranscript();
				publishContextUsage();
				const last = event.messages.findLast(message => message.role === "assistant");
				binding.turnFinished(
					last?.stopReason === "stop" &&
						last.content.some(part => part.type === "text" && part.text.trim() !== ""),
				);
				void refreshBranch();
				break;
			}
			case "turn_end":
				publishContextUsage();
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
				if (providers.length > 0) providers = readProviders();
				syncScheduler();
				publishWorkspace();
				publishContextUsage();
				break;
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
	const unsubscribeSettings = settings.onLayersChange(() => publishWorkspace());

	const handleAction = async (action: DesktopAction): Promise<void> => {
		if (closed) return;
		switch (action.kind) {
			case "answer":
			case "cancel":
			case "edit":
				dialogs.handle(action);
				return;
			case "prepare-new-tab":
				await prepareNewTab(action);
				return;
			default:
				break;
		}
		await runtimeReady.promise;
		if (closed || desktopClosed.aborted) return;
		if (
			action.kind === "provider-login-open" ||
			action.kind === "provider-login-input" ||
			action.kind === "provider-login-cancel"
		) {
			providerLogin.handle(action);
			return;
		}
		if (action.kind === "extensions-close") {
			closeExtensionView();
			return;
		}
		try {
			if (action.kind === "browser-tool" || action.kind === "browser-open-links") {
				const id = manager.getSessionId();
				await serializeWrite(async () => {
					if (!sessionIsCurrent(id)) return;
					try {
						await applyDesktopBrowserPreference(session.settings, action);
					} catch (error) {
						binding.setSettingsStatus(errorMessage(error));
					}
					publishWorkspace();
				});
				return;
			}
			if (action.kind.startsWith("pairing-")) {
				await pairing.handle(action);
				return;
			}
			switch (action.kind) {
				case "terminal-open":
				case "terminal-new":
				case "terminal-select":
					if (session.isSessionTransitioning || session.isDisposed) {
						binding.setTerminal({
							id: action.value,
							state: "error",
							lines: [],
							status: "Wait for the active workspace.",
						});
						return;
					}
					await terminal.handle(projectPath, action);
					return;
				case "terminal-input":
				case "terminal-resize":
				case "terminal-close":
				case "terminal-hide":
				case "terminal-rename":
				case "terminal-suspend":
				case "terminal-resume":
					await terminal.handle(projectPath, action);
					return;
				case "workspace-pane": {
					const cwd = projectPath;
					if (session.isDisposed || manager.getCwd() !== cwd) return;
					const panel = await readDesktopPane(cwd, action);
					if (!closed && manager.getCwd() === cwd) binding.setPane(panel);
					return;
				}
				case "composer-complete": {
					const activeId = manager.getSessionId();
					if (!sessionIsCurrent(activeId)) return;
					pendingCompletion?.abort();
					const controller = new AbortController();
					pendingCompletion = controller;
					try {
						const panel = await readDesktopCompletion(session, action, controller.signal);
						if (!controller.signal.aborted && sessionIsCurrent(activeId)) binding.setPane(panel);
					} catch (error) {
						if (!controller.signal.aborted && sessionIsCurrent(activeId)) {
							binding.setPane({
								requestId: action.answers.requestId ?? "",
								kind: "composer-complete",
								path: "",
								entries: [],
								text: "",
								error: errorMessage(error),
								truncated: false,
							});
						}
					} finally {
						if (pendingCompletion === controller) pendingCompletion = undefined;
					}
					return;
				}
				default:
					break;
			}
			if (action.kind === "btw-history") {
				await sideQuestions.history();
				return;
			}
			if (action.kind === "btw-ask") {
				await sideQuestions.ask(action.value, action.answers.topic);
				return;
			}
			if (action.kind === "btw-stop") {
				sideQuestions.cancel();
				return;
			}
			if (session.isDisposed && action.kind !== "project-open") {
				const message = "Close and reopen the session to continue.";
				if (action.kind === "send") binding.setSendResult(message);
				else if (action.kind.startsWith("session-")) binding.setSessionStatus(message);
				else if (action.kind === "project-open") binding.setProjectOpenError(message);
				return;
			}
			switch (action.kind) {
				case "worktrees-refresh":
				case "worktrees-create":
				case "worktrees-remove": {
					const id = manager.getSessionId();
					const request = ++worktreesRequest;
					const next =
						action.kind === "worktrees-refresh"
							? await pendingSettings.then(() =>
									sessionIsCurrent(id) ? readDesktopWorktrees(session) : undefined,
								)
							: await serializeWrite(() =>
									sessionIsCurrent(id)
										? applyDesktopWorktreeAction(session, action)
										: Promise.resolve(undefined),
								);
					if (next && request === worktreesRequest && sessionIsCurrent(id)) binding.setWorktrees(next);
					return;
				}
				case "server-refresh":
				case "server-start": {
					const id = manager.getSessionId();
					const cwd = manager.getCwd();
					const request = ++serverRequest;
					const next =
						action.kind === "server-refresh"
							? await pendingSettings.then(() => (sessionIsCurrent(id) ? readDesktopServer(cwd) : undefined))
							: await serializeWrite(() =>
									sessionIsCurrent(id) ? applyDesktopServerAction(cwd, action) : Promise.resolve(undefined),
								);
					if (next && request === serverRequest && sessionIsCurrent(id)) binding.setServer(next);
					return;
				}
				case "context-view":
					binding.setContextPage(readDesktopContextPage(session, action));
					return;
				case "context-body":
					binding.setContextBody(readDesktopContextBody(session, action));
					return;
				case "prompt-history":
					binding.setPromptHistory({ requestId: action.value, prompts: transcript.promptHistory() });
					return;
				case "prompt-jump": {
					const rowId = transcript.revealPrompt(action.value);
					if (rowId) binding.revealPrompt(rowId);
					else binding.setStatus("That prompt is no longer in this session’s history.");
					return;
				}
				case "extensions-list":
				case "extensions-toggle":
					openExtensionView(action);
					return;
				case "project-open": {
					try {
						openedProject = await serializeWrite(async () => {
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
					const section =
						action.value === "defaultModelId" || action.value === "titleModelId" ? "models" : undefined;
					binding.setSettingsStatus("", section);
					try {
						await serializeWrite(() =>
							action.value === "sessionServers"
								? writeDesktopSessionServers(settings, action.answers.value)
								: applyDesktopPreference(
										session.settings,
										session,
										modelRegistry,
										action.value,
										action.answers.value,
									),
						);
					} catch (error) {
						if (!closed) binding.setSettingsStatus(errorMessage(error), section);
					} finally {
						publishWorkspace();
					}
					return;
				}
				case "refresh-providers": {
					const id = manager.getSessionId();
					try {
						await modelRegistry.authStorage.credentials.reload();
						if (sessionIsCurrent(id)) {
							providers = readProviders();
							if (modelRegistry.getError()) {
								binding.setSettingsStatus(
									"OMP could not load models.yml. Fix the file and refresh models.",
									"providers",
								);
							}
							publishWorkspace();
						}
					} catch {
						if (sessionIsCurrent(id)) {
							binding.setSettingsStatus(
								"Could not load provider credentials. Reopen Settings to try again.",
								"providers",
							);
						}
					}
					return;
				}
				case "provider-login": {
					const id = manager.getSessionId();
					binding.setSettingsStatus("", "providers");
					try {
						const message = await providerLogin.start(action.value);
						if (message && sessionIsCurrent(id)) binding.setSettingsStatus(message, "providers");
					} catch (error) {
						if (sessionIsCurrent(id)) binding.setSettingsStatus(errorMessage(error), "providers");
					} finally {
						if (sessionIsCurrent(id)) {
							providers = readProviders();
							publishWorkspace();
						}
					}
					return;
				}
				case "provider-key":
				case "provider-remove-key":
				case "provider-use-account":
				case "provider-remove-account":
				case "provider-enabled": {
					binding.setSettingsStatus("", "providers");
					const id = manager.getSessionId();
					try {
						const message = await serializeWrite(() => {
							if (!sessionIsCurrent(id)) throw new Error("The active session changed.");
							return applyDesktopProviderAction(action, session, modelRegistry);
						});
						if (sessionIsCurrent(id)) binding.setSettingsStatus(message, "providers");
					} catch (error) {
						if (sessionIsCurrent(id)) binding.setSettingsStatus(errorMessage(error), "providers");
					} finally {
						if (sessionIsCurrent(id)) {
							providers = readProviders();
							publishWorkspace();
						}
					}
					return;
				}
				case "model-picker-refresh":
					publishWorkspace();
					return;
				case "model-favorite": {
					const id = manager.getSessionId();
					try {
						await serializeWrite(async () => {
							if (sessionIsCurrent(id)) await applyDesktopModelFavorite(session.settings, modelRegistry, action);
						});
					} catch (error) {
						if (sessionIsCurrent(id)) binding.setStatus(errorMessage(error));
					} finally {
						if (sessionIsCurrent(id)) publishWorkspace();
					}
					return;
				}
				case "model-visibility":
				case "model-visibility-provider":
				case "model-visibility-reset": {
					const id = manager.getSessionId();
					binding.setSettingsStatus("", "models");
					try {
						const message = await serializeWrite(() => {
							if (!sessionIsCurrent(id)) throw new Error("The active session changed.");
							return applyDesktopModelVisibility(session.settings, modelRegistry, action);
						});
						if (sessionIsCurrent(id)) binding.setSettingsStatus(message, "models");
					} catch (error) {
						if (sessionIsCurrent(id)) binding.setSettingsStatus(errorMessage(error), "models");
					} finally {
						publishWorkspace();
					}
					return;
				}
				case "refresh-models": {
					if (refreshingModels) return;
					refreshingModels = true;
					const id = manager.getSessionId();
					binding.setSettingsStatus("Refreshing model catalog…", "models");
					try {
						await serializeWrite(async () => {
							if (!sessionIsCurrent(id)) return;
							await modelRegistry.authStorage.credentials.reload();
							await modelRegistry.refresh("online", { refreshCommandCredentials: true });
							await session.refreshScopedModels();
						});
						if (sessionIsCurrent(id)) {
							const failures = modelRegistry.getDiscoveryFailures({ runtimeOnly: false });
							binding.setSettingsStatus(
								modelRegistry.getError()
									? "OMP could not load models.yml. Fix the file and refresh models."
									: failures.length > 0
										? `Model refresh did not complete for: ${failures.map(({ provider }) => provider).join(", ")}.`
										: "Model catalog refreshed.",
								"models",
							);
						}
					} catch {
						if (sessionIsCurrent(id)) binding.setSettingsStatus("Could not refresh the model catalog.", "models");
					} finally {
						refreshingModels = false;
						if (sessionIsCurrent(id)) {
							if (providers.length > 0) providers = readProviders();
							publishWorkspace();
						}
					}
					return;
				}
				case "session-rename":
				case "session-pin":
				case "session-archive": {
					try {
						await serializeWrite(() => library.apply(action));
						publishWorkspace();
						binding.setSessionStatus("");
					} catch (error) {
						binding.setSessionStatus(errorMessage(error));
					}
					return;
				}
				case "session-regenerate-title": {
					const id = manager.getSessionId();
					if (
						action.value !== id ||
						!manager.isSessionOnDisk() ||
						session.isSessionTransitioning ||
						regeneratingTitle
					)
						return;
					regeneratingTitle = true;
					binding.setStatus("Regenerating title…");
					let status = "";
					try {
						const generation = session.renameTitle(undefined, desktopClosed);
						const revision = manager.titleRevision;
						const title = await generation;
						if (!sessionIsCurrent(id) || manager.titleRevision !== revision) return;
						if (!title) {
							status =
								title === null
									? "Could not generate a title. Use Rename to set one."
									: "Title generation cancelled.";
						} else if (!(await manager.setSessionName(title, "user"))) {
							status = "Could not save the generated title.";
						}
					} catch (error) {
						status = errorMessage(error);
					} finally {
						regeneratingTitle = false;
						if (sessionIsCurrent(id)) binding.setStatus(status);
					}
					return;
				}
				case "context-export":
				case "session-export": {
					const raw = action.kind === "context-export";
					const activeId = manager.getSessionId();
					try {
						if (!raw && (!manager.isSessionOnDisk() || manager.getSessionFile() !== action.value)) {
							throw new Error("Open the saved session before exporting it.");
						}
						const selectedByPicker = Boolean(action.answers.path);
						let destination = action.answers.path;
						if (!destination) {
							const result = await dialogs.present({
								title: raw ? "Export raw session" : "Export session as HTML",
								fields: [
									{
										id: "path",
										label: raw ? "Absolute path for a new JSONL file" : "Absolute path for a new HTML file",
										kind: "text",
										options: [],
										value: "",
										required: true,
									},
								],
							});
							if (result.kind === "cancel") {
								if (!raw) binding.setSessionStatus("");
								return;
							}
							destination = result.answers.path;
						}
						const exported = await serializeWrite(() => {
							if (!sessionIsCurrent(activeId) || (!raw && manager.getSessionFile() !== action.value)) {
								throw new Error("The active session changed before export.");
							}
							return raw
								? exportDesktopContext(session, destination, selectedByPicker)
								: exportDesktopSession(session, destination, selectedByPicker);
						});
						if (!raw) binding.setSessionStatus("");
						binding.setStatus(`Exported to ${exported}`);
					} catch (error) {
						if (raw) binding.setStatus(`Export failed: ${errorMessage(error)}`);
						else binding.setSessionStatus(errorMessage(error));
					}
					return;
				}
				case "automation-run": {
					if (
						!sessionIsCurrent(action.answers.sessionId) ||
						session.isSessionTransitioning ||
						session.isCompacting ||
						session.isStreaming ||
						session.isRunActive ||
						session.hasAdmittedSubmission ||
						!session.model
					)
						return;
					using store = AutomationStore.openExisting();
					const job = store?.get(action.value);
					const file = manager.getSessionFile();
					if (
						!store ||
						!job ||
						job.session_id !== manager.getSessionId() ||
						!file ||
						job.file !== resolveEquivalentPath(file) ||
						job.cwd !== projectIdentity ||
						!manager.claimExactJournal()
					)
						return;
					const token = store.claim(job);
					if (!token) return;
					let failure = "";
					try {
						await deliverAutomation(session, job);
					} catch (error) {
						failure = errorMessage(error);
					} finally {
						store.finish(job.id, token, failure ? "failed" : "completed", failure);
					}
					if (failure && sessionIsCurrent(job.session_id)) binding.setStatus(`Automation failed: ${failure}`);
					return;
				}
				case "automation-add":
				case "automation-events":
				case "automation-change": {
					const { requestId, sessionId, operation, trigger, when, repeat, text, zone, server, event, eventArgs } =
						action.answers;
					const current = () => sessionIsCurrent(sessionId) && !session.isSessionTransitioning;
					try {
						if (!current()) throw new Error("The target session has changed.");
						if (action.kind === "automation-events") {
							const names = await listAutomationEvents(server ?? "", modelRegistry.authStorage, desktopClosed);
							if (!current()) throw new Error("The target session has changed.");
							if (!names.length) throw new Error("This server has no push events with a usable schema.");
							binding.setAutomationResult(requestId, "", names);
							return;
						}
						if (action.kind === "automation-add") {
							if (parsedArgs.noSession)
								throw new Error("Save the chat before scheduling a background automation.");
							if (!text?.trim()) throw new Error("Write the prompt to schedule.");
							if (!session.model)
								throw new Error("Select a model in this chat before scheduling an automation.");
							const timing =
								trigger === "cron"
									? { kind: "cron" as const, cron: normalizeAutomationCron(when ?? "", zone ?? "") }
									: trigger === "event"
										? {
												kind: "event" as const,
												event: await prepareAutomationEvent(
													server ?? "",
													event ?? "",
													eventArgs ?? "",
													modelRegistry.authStorage,
													desktopClosed,
												),
											}
										: {
												kind: "time" as const,
												...(await resolveDesktopAutomationTiming(when, repeat ?? "", () =>
													session.resolveRateLimitResetAt(AbortSignal.timeout(10_000)),
												)),
											};
							if (!current()) throw new Error("The target session has changed.");
							if (!manager.claimExactJournal())
								throw new Error("This chat is already open for writing in another OMP process.");
							await manager.ensureOnDisk();
							await manager.flush();
							const file = manager.getSessionFile();
							const cwd = resolveEquivalentPath(manager.getCwd());
							const headerCwd = manager.getHeader()?.cwd;
							if (
								!current() ||
								!file ||
								!manager.isSessionOnDisk() ||
								!headerCwd ||
								resolveEquivalentPath(headerCwd) !== cwd
							) {
								throw new Error("Save the chat in its current project before scheduling an automation.");
							}
							using store = new AutomationStore();
							await ensureAutomationService(desktopClosed);
							if (
								!current() ||
								manager.getSessionFile() !== file ||
								resolveEquivalentPath(manager.getCwd()) !== cwd
							) {
								throw new Error("The target session has changed.");
							}
							const target = {
								file: resolveEquivalentPath(file),
								session_id: sessionId,
								cwd,
								title: desktopTitle(manager.getSessionName() ?? "New session"),
							};
							const prompt = text.trim();
							if (timing.kind === "cron") store.addCron(target, prompt, timing.cron);
							else if (timing.kind === "event") store.addEvent(target, prompt, timing.event);
							else store.add(target, prompt, timing.dueAt, timing.intervalMs);
							publishWorkspace();
							void refreshSession(file);
						} else if (operation === "pause" || operation === "resume" || operation === "cancel") {
							changeDesktopAutomation(scheduler, Number(action.value), operation);
						} else {
							throw new Error("Unknown automation action.");
						}
						await manager.flush();
						binding.setAutomationResult(requestId, "");
					} catch (error) {
						binding.setAutomationResult(requestId, errorMessage(error));
					}
					return;
				}
				case "agent-mode":
					agentMode.choose(action.value);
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
				case "model": {
					if (isDesktopModelHidden(session.settings, action.value)) {
						binding.setStatus("This model is hidden from the picker. Show it in Settings → Models.");
						return;
					}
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
					const activeId = manager.getSessionId();
					let admitted = false;
					const onPromptAdmitted = () => {
						if (admitted) return;
						admitted = true;
						if (!closed && manager.getSessionId() === activeId) binding.setSendResult("");
					};
					const canSend = (): boolean => {
						if (closed || desktopClosed.aborted || manager.getSessionId() !== activeId) return false;
						if (session.isSessionTransitioning) throw new Error("Wait for the session change before sending.");
						return true;
					};
					try {
						const prepared = await prepareDesktopPrompt(action, session);
						const { images, streamingBehavior } = prepared;
						let text = prepared.text;
						if (!canSend()) return;
						const builtin = text.startsWith("/") ? desktopBuiltin(action.value.trim()) : undefined;
						if (builtin) {
							const output: string[] = [];
							let reportTitle: string | undefined;
							const result = await serializeWrite(async () => {
								if (!canSend()) return true as const;
								return executeDesktopBuiltin(builtin, text, {
									session,
									sessionManager: manager,
									settings: session.settings,
									cwd: manager.getCwd(),
									signal: desktopClosed,
									plan: agentMode,
									openFork: () => {
										if (!manager.isSessionOnDisk())
											throw new Error("Send a prompt before forking this session.");
										if (session.isStreaming)
											throw new Error("Wait for this session to finish before forking.");
										onPromptAdmitted();
										binding.setPromptHistory({ prompts: transcript.promptHistory() });
									},
									askSideQuestion: question => sideQuestions.command(question),
									output: message => {
										output.push(message);
									},
									report: (title, message) => {
										reportTitle = title;
										output.push(message);
									},
									refreshCommands: () => pendingCompletion?.abort(),
									reloadPlugins: async () => {
										const registry = await resolveActiveProjectRegistryPath(manager.getCwd());
										clearPluginRootsAndCaches(registry ? [registry] : undefined);
										await session.refreshSkillsAndCommands();
									},
									notifySessionPinChanged: async () => {
										await library.load();
										publishWorkspace();
									},
									notifyConfigChanged: () => {
										publishWorkspace();
										publishContextUsage();
									},
								});
							});
							if (!canSend()) return;
							if (result === true) onPromptAdmitted();
							const message = sanitizeText(output.join("\n")).trim();
							if (message) {
								if (reportTitle || message.includes("\n")) {
									const fence = markdownFenceFor(message);
									void dialogs.present({
										title: reportTitle ?? `/${builtin.command.name}`,
										fields: [
											{
												id: "output",
												kind: "markdown",
												label: "",
												options: [],
												value: `${fence}text\n${message}\n${fence}`,
												required: false,
											},
										],
									});
								} else {
									binding.setStatus(message);
								}
							}
							if (result === true) return;
							text = result;
						}
						const skill = text.includes("/skill:")
							? await buildSkillCommandPrompt(skillPromptContext, text, streamingBehavior, images)
							: undefined;
						if (!canSend()) return;
						if (skill) {
							const dispatched = await session.promptCustomMessage(skill.message, {
								...skill.options,
								onPromptAdmitted,
							});
							if (!dispatched) throw new Error("The skill prompt was not sent.");
						} else {
							if (text.startsWith("/skill:"))
								throw new Error("That skill command is not available in this session.");
							if (text.startsWith("/")) {
								const commands = await loadSlashCommands({
									cwd: manager.getCwd(),
									extensionRoots: session.effectiveExtensionRoots,
								});
								if (!canSend()) return;
								session.setSlashCommands(commands);
							}
							await session.prompt(text, {
								images,
								streamingBehavior,
								onPromptAdmitted,
								throwOnDrop: true,
								userInitiated: true,
							});
						}
						onPromptAdmitted();
					} catch (error) {
						if (!closed && manager.getSessionId() === activeId) {
							if (admitted) binding.setStatus(`Send failed: ${errorMessage(error)}`);
							else binding.setSendResult(errorMessage(error));
						}
					}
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
	agentMode.restore();
	session.setSessionBeforeSwitchReconciler(() => sideQuestions.close());
	session.setSessionSwitchReconciler(async () => {
		const id = manager.getSessionId();
		if (sideQuestionSessionId !== id) {
			sideQuestionSessionId = id;
			binding.updateSideQuestions({ kind: "reset" });
			await sideQuestions.close().catch(error => {
				logger.warn("Desktop could not save side-question history", { error: errorMessage(error) });
			});
		}
		agentMode.restore();
	});
	binding.setBusy(session.agent.state.isStreaming);
	const { messages, messageEntryIds } = displayContext();
	transcript.hydrate(messages, messageEntryIds);
	publishWorkspace();
	publishSchedule();
	publishContextUsage(true);
	void refreshBranch();
	if (!parsedArgs.noSession) {
		void loadHistory();
		void refreshSession(manager.getSessionFile());
	}
	binding.setStatus(options.notices.join("\n"));
	notifyDesktopReady();

	try {
		if (!desktopClosed.aborted) {
			await initializeExtensions(session, {
				mode: "desktop",
				uiContext: ui,
				reportSendError: (_action, error) => binding.setStatus(`Extension send failed: ${error.message}`),
				reportRuntimeError: error => binding.setStatus(`Extension error (${error.event}): ${error.error}`),
				wrapSessionChange: async change => {
					extensionTransitions++;
					try {
						await pairing.stop("Pairing ended because you switched sessions.");
						const result = await change();
						if (result.cancelled === false) {
							syncSession(true);
							syncScheduler();
						}
						return result;
					} finally {
						extensionTransitions--;
					}
				},
			});
		}
		ready = true;
		runtimeReady.resolve();
		if (desktopClosed.aborted) return;
		syncScheduler();
		options.startDeferredWork?.();
		if (options.startDeferredWork) {
			void modelRegistry.awaitInitialBackgroundRefresh(desktopClosed).then(() => {
				if (closed || desktopClosed.aborted || session.isDisposed) return;
				if (providers.length > 0) providers = readProviders();
				publishWorkspace();
			});
		}
		const canSubmitInitial = () => manager.getSessionId() === launchSessionId;
		await submitInitialPrompts(session, options, transcript, canSubmitInitial);
		await waitForDesktopClose();
	} finally {
		closed = true;
		pendingCompletion?.abort();
		providerLogin.cancel();
		closeExtensionView();
		terminal.close();
		scheduler.stop();
		unsubscribeSchedule();
		runtimeReady.resolve();
		setCfgApprovalHost(null);
		session.setSessionBeforeSwitchReconciler(null);
		session.setSessionSwitchReconciler(null);
		desktopClosed.removeEventListener("abort", stopForClose);
		unsubscribe();
		unsubscribeName();
		unsubscribeSettings();
		transcript.close();
		dialogs.shutdown();
		await pairing.stop("The desktop session closed.").catch(error => {
			logger.debug("Desktop pairing shutdown failed", { error: errorMessage(error) });
		});
		await sideQuestions.close().catch(error => {
			logger.warn("Desktop could not save side-question history", { error: errorMessage(error) });
		});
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
