import * as path from "node:path";
import { errorMessage, ptree, sanitizeText } from "@oh-my-pi/pi-utils";
import { formatModelStringWithRouting } from "../../config/model-resolver";
import type { SessionSearchEntry } from "../../session/session-search";
import type { ConfiguredThinkingLevel } from "../../utils/render-utils";
import { RpcClient } from "../rpc/rpc-client";
import type { RpcModelPickerRow } from "../rpc/rpc-model-picker";
import type { RpcExtensionUIRequest, RpcExtensionUIResponse, RpcSessionState } from "../rpc/rpc-types";
import { formatProviderName } from "../view-model/chrome/format";
import type { DesktopAction, DesktopWorkspace } from "./binding";
import { createDesktopUIContext, DesktopDialogQueue } from "./dialogs";
import { prepareDesktopPrompt } from "./prompt-input";
import { desktopSessionSsh } from "./session-sources";
import { createDesktopSessionBinding, type DesktopSessionMessage, type DesktopSessionPort } from "./session-wire";
import { DesktopTranscript } from "./transcript";

/** One SSH subprocess per tab, with no local credentials, browser tools or filesystem paths injected. */
export function spawnRemoteDesktopSession(
	server: string,
	target: SessionSearchEntry,
	local: DesktopWorkspace,
	post: (message: DesktopSessionMessage) => void,
	onExit: (code: number, message?: string) => void,
): DesktopSessionPort {
	const exited = Promise.withResolvers<number>();
	const controller = new AbortController();
	const binding = createDesktopSessionBinding(post);
	const transcript = new DesktopTranscript(binding);
	const dialogs = new DesktopDialogQueue(binding);
	const ui = createDesktopUIContext(binding, dialogs);
	let stop = false;
	let ready = false;
	let version = 0;
	let state: RpcSessionState | undefined;
	let modelRows: RpcModelPickerRow[] = [];
	let commandRevision = 0;
	const requests = new Map<string, AbortController>();
	const rpc = new RpcClient({
		args: [...(target.cwd ? ["--cwd", target.cwd] : []), "--allow-home", "--resume", target.file],
		spawn: args => {
			controller.signal.throwIfAborted();
			const child = ptree.spawn(desktopSessionSsh(server, args), { stdin: "pipe", signal: controller.signal });
			void child.exited.then(
				code => disconnected(code, child.peekStderr().trim()),
				error => disconnected(1, errorMessage(error)),
			);
			return child;
		},
	});

	function disconnected(code: number, reason: string): void {
		if (!stop && ready) {
			void finish(code);
			onExit(code, reason ? `${server}: ${sanitizeText(reason).slice(-512)}` : `Disconnected from ${server}.`);
		}
	}

	async function finish(code = 0): Promise<void> {
		if (stop) return;
		stop = true;
		clearTimeout(deadline);
		for (const request of requests.values()) request.abort();
		dialogs.shutdown();
		transcript.close();
		controller.abort();
		await rpc.stop();
		exited.resolve(code);
	}

	function publish(next: RpcSessionState): void {
		state = next;
		const model = next.model;
		const modelId = model ? formatModelStringWithRouting(model) : "";
		binding.setWorkspace({
			...local,
			remote: { alias: server, project: target.cwd },
			title: next.sessionName?.trim() || target.title,
			projectName: path.posix.basename(target.cwd) || server,
			projectPath: "",
			branch: "",
			activeSessionId: "",
			sessionId: next.sessionId,
			modelId,
			modelLabel: model?.name || model?.id || "",
			modelProvider: model ? formatProviderName(model.provider) : "",
			effortId: next.configuredThinkingLevel ?? next.thinkingLevel ?? "",
			planAvailable: false,
			planActive: false,
			startOnHome: false,
			sessionSwitched: false,
			efforts: (next.thinkingLevels ?? []).map(id => ({ id, label: id[0].toUpperCase() + id.slice(1) })),
			models: modelRows.map(row => ({
				id: `${row.provider}/${row.id}`,
				label: row.name,
				provider: formatProviderName(row.provider),
				providerId: row.provider,
				hidden: false,
				favorite: false,
				free: false,
			})),
			openedProject: "",
			sessions: [],
			projects: [],
		});
	}

	async function refresh(): Promise<void> {
		const request = ++version;
		try {
			const next = await rpc.getState();
			if (!stop && request === version) publish(next);
		} catch (error) {
			if (!stop && request === version) binding.setStatus(errorMessage(error));
		}
	}

	async function handle(action: DesktopAction): Promise<void> {
		if (stop || dialogs.handle(action)) return;
		try {
			switch (action.kind) {
				case "send": {
					const attachments = action.answers.attachments;
					if (attachments && attachments !== "[]")
						throw new Error("Local attachments cannot be sent to an SSH session.");
					const prepared = await prepareDesktopPrompt(action, { sessionManager: { getCwd: () => target.cwd } });
					await rpc.prompt(
						prepared.text,
						undefined,
						prepared.streamingBehavior === "steer" ? "steer" : "followUp",
					);
					binding.setSendResult("");
					break;
				}
				case "stop":
					await rpc.abort();
					break;
				case "model": {
					const model = modelRows.find(row => `${row.provider}/${row.id}` === action.value);
					if (!model) throw new Error("The remote model list changed.");
					await rpc.setModel(model.provider, model.id);
					await refresh();
					break;
				}
				case "effort": {
					const level = state?.thinkingLevels?.find((value: ConfiguredThinkingLevel) => value === action.value);
					if (!level) throw new Error("The remote effort list changed.");
					await rpc.setThinkingLevel(level);
					await refresh();
					break;
				}
				case "composer-complete": {
					const revision = ++commandRevision;
					const query = action.value.toLowerCase();
					const entries =
						action.answers.mode === "command"
							? (await rpc.getAvailableCommands())
									.filter(
										command =>
											command.name.toLowerCase().includes(query) ||
											command.aliases?.some(alias => alias.toLowerCase().includes(query)),
									)
									.slice(0, 80)
									.map(command => ({
										path: `/${command.name}`,
										label: `/${command.name}`,
										kind: "command",
										status: command.description ?? "",
									}))
							: [];
					if (!stop && revision === commandRevision)
						binding.setPane({
							requestId: action.answers.requestId,
							kind: "composer-complete",
							path: "",
							entries,
							text: "",
							error: "",
							truncated: false,
						});
					break;
				}
			}
		} catch (error) {
			if (stop) return;
			const message = errorMessage(error);
			if (action.kind === "send") binding.setSendResult(message);
			else if (action.kind === "composer-complete")
				binding.setPane({
					requestId: action.answers.requestId,
					kind: "composer-complete",
					path: "",
					entries: [],
					text: "",
					error: message,
					truncated: false,
				});
			else binding.setStatus(message);
		}
	}

	async function receiveDialog(req: RpcExtensionUIRequest): Promise<void> {
		if (stop) return;
		if (req.method === "cancel") {
			requests.get(req.targetId)?.abort();
			return;
		}
		if (req.method === "notify" || req.method === "setStatus") {
			binding.setStatus(req.method === "notify" ? req.message : (req.statusText ?? ""));
			return;
		}
		if (
			req.method !== "select" &&
			req.method !== "confirm" &&
			req.method !== "input" &&
			req.method !== "editor" &&
			req.method !== "form" &&
			req.method !== "ask"
		)
			return;
		const request = new AbortController();
		requests.set(req.id, request);
		const options = { signal: request.signal, timeout: "timeout" in req ? req.timeout : undefined };
		const header = { type: "extension_ui_response", id: req.id } as const;
		const title = (label: string) => `${server} · ${label}`;
		let response: RpcExtensionUIResponse = { ...header, cancelled: true };
		try {
			switch (req.method) {
				case "select": {
					const value = await ui.select(title(req.title), req.options, options);
					if (value !== undefined) response = { ...header, value };
					break;
				}
				case "confirm":
					response = { ...header, confirmed: await ui.confirm(title(req.title), req.message, options) };
					break;
				case "input": {
					const value = await ui.input(title(req.title), req.placeholder, { ...options, secret: req.secret });
					if (value !== undefined) response = { ...header, value };
					break;
				}
				case "editor": {
					const value = await ui.editor(title(req.title), req.prefill, options);
					if (value !== undefined) response = { ...header, value };
					break;
				}
				case "form": {
					const result = await ui.formDialog?.(req.html, options);
					if (result) response = { ...header, data: result.data };
					break;
				}
			}
		} catch (error) {
			if (!stop) binding.setStatus(errorMessage(error));
		} finally {
			requests.delete(req.id);
		}
		if (!stop && !request.signal.aborted) rpc.respondToExtensionUI(response);
	}

	rpc.onExtensionUIRequest(
		req =>
			void receiveDialog(req).catch(error => {
				if (!stop) binding.setStatus(errorMessage(error));
			}),
	);
	rpc.onSessionEvent(event => {
		if (stop) return;
		transcript.handle(event);
		if (event.type === "agent_start") {
			binding.setBusy(true);
			binding.setStatus("");
		} else if (event.type === "agent_end") {
			binding.setBusy(false);
		} else if (event.type === "model_changed" || event.type === "thinking_level_changed") {
			void refresh();
		}
	});
	rpc.onPromptResult(result => {
		if (stop) return;
		if (result.error) binding.setStatus(result.error.message);
		if (result.sessionSettled) void refresh();
	});
	rpc.onSessionSettled(() => void refresh());

	const deadline = setTimeout(() => {
		if (stop || ready) return;
		void finish(1);
		onExit(1, `Timed out opening the session on ${server}.`);
	}, 12_000);
	void (async () => {
		try {
			await rpc.start();
			const next = await rpc.getState();
			if (next.sessionId !== target.id || !next.sessionFile)
				throw new Error("The remote transcript changed or is already owned by another process.");
			const messages = await rpc.getMessages();
			if (stop) return;
			transcript.hydrate(messages);
			publish(next);
			binding.setBusy(next.isStreaming);
			ready = true;
			clearTimeout(deadline);
			post({ type: "ready" });
			modelRows = (await rpc.getModelPicker("", 250)).rows;
			if (!stop && state) publish(state);
		} catch (error) {
			if (stop) return;
			const message = `${server}: ${sanitizeText(errorMessage(error)).slice(0, 768)}`;
			if (ready) binding.setStatus(message);
			else {
				void finish(1);
				onExit(1, message);
			}
		}
	})();
	return {
		dispatch: action => void handle(action),
		shutdown: () => void finish(),
		terminate: () => void finish(1),
		exited: exited.promise,
	};
}
