/**
 * Provider sign-in for the native Providers page.
 *
 * OMP's auth library runs the flow; this bridge publishes only what the window
 * draws (URL, instructions, one question) and feeds the typed answer back.
 * Answers and provider errors never enter a publication, a status line or a
 * log: a rejected token exchange can quote the submitted code.
 */
import { PASTE_CODE_LOGIN_PROVIDERS } from "@oh-my-pi/pi-ai";
import { LoginCancelledError } from "@oh-my-pi/pi-ai/error";
import { getOAuthProviders } from "@oh-my-pi/pi-ai/oauth";
import type { OAuthPrompt } from "@oh-my-pi/pi-ai/oauth/types";
import { logger } from "@oh-my-pi/pi-utils";
import type { AgentSession } from "../../session/agent-session";
import { captureBrowserSession } from "../../utils/browser-session";
import { openPath } from "../../utils/open";
import type {
	DesktopAction,
	DesktopProviderLogin as DesktopProviderLoginPayload,
	DesktopProviderPrompt,
} from "./binding";

const STARTING_MESSAGE = "Starting sign-in…";
const BROWSER_MESSAGE = "Waiting for you to finish sign-in…";
const MANUAL_CODE_MESSAGE = "Paste the authorization code (or full redirect URL):";
const MAX_ANSWER_LENGTH = 16_384;
const LOOPBACK_HOSTS = new Set(["localhost", "127.0.0.1", "[::1]"]);

/**
 * The native sheet copies and opens this string. Only plain web authorization
 * links qualify: HTTPS anywhere, HTTP on loopback, and no embedded
 * credentials. Anything else (vendor schemes, file:, javascript:) would be
 * handed to `xdg-open`/a clipboard, so it never leaves this bridge.
 */
function webAuthorizationUrl(value: string | undefined): string {
	const trimmed = value?.trim();
	if (!trimmed) return "";
	let url: URL;
	try {
		url = new URL(trimmed);
	} catch {
		return "";
	}
	if (url.username !== "" || url.password !== "") return "";
	if (url.protocol === "https:") return trimmed;
	if (url.protocol === "http:" && LOOPBACK_HOSTS.has(url.hostname.toLowerCase())) return trimmed;
	return "";
}

interface PendingPrompt {
	readonly prompt: DesktopProviderPrompt;
	resolve(value: string): void;
	reject(error: Error): void;
	detach(): void;
}

interface LoginFlow {
	readonly id: string;
	readonly methodId: string;
	readonly providerId: string;
	readonly title: string;
	readonly workspaceSessionId: string;
	readonly controller: AbortController;
	message: string;
	url: string;
	launchUrl: string;
	instructions: string;
	promptSequence: number;
	readonly prompts: PendingPrompt[];
	cancelled: boolean;
}

/** One in-flight provider sign-in, published into the native login sheet. */
export class DesktopProviderLogin {
	readonly #session: AgentSession;
	readonly #publish: (login: DesktopProviderLoginPayload | null) => void;
	#flow: LoginFlow | undefined;
	#sequence = 0;

	constructor(session: AgentSession, publish: (login: DesktopProviderLoginPayload | null) => void) {
		this.#session = session;
		this.#publish = publish;
	}

	/**
	 * Start the provider's sign-in. Resolves with the safe status the host
	 * shows; a failed flow rejects with text that cannot contain an answer.
	 */
	async start(methodId: string): Promise<string> {
		const session = this.#session;
		if (session.isDisposed) throw new Error("Close and reopen the workspace to continue.");
		const method = getOAuthProviders().find(candidate => candidate.id === methodId && candidate.available);
		if (!method) throw new Error("That sign-in method is not available.");
		this.#abortFlow(this.#flow);

		const flow: LoginFlow = {
			id: `${methodId}:${++this.#sequence}`,
			methodId,
			providerId: method.storeCredentialsAs ?? methodId,
			title: method.name,
			workspaceSessionId: session.sessionManager.getSessionId(),
			controller: new AbortController(),
			message: STARTING_MESSAGE,
			url: "",
			launchUrl: "",
			instructions: "",
			promptSequence: 0,
			prompts: [],
			cancelled: false,
		};
		this.#flow = flow;
		this.#publishFlow(flow);

		try {
			const identity = await session.modelRegistry.authStorage.oauth.login(methodId, {
				signal: flow.controller.signal,
				onAuth: info => {
					if (!this.#isCurrent(flow)) return;
					flow.url = webAuthorizationUrl(info.url);
					flow.launchUrl = webAuthorizationUrl(info.launchUrl);
					flow.instructions = info.instructions ?? "";
					if (flow.message === STARTING_MESSAGE) flow.message = BROWSER_MESSAGE;
					this.#publishFlow(flow);
				},
				onProgress: message => {
					if (!this.#isCurrent(flow)) return;
					flow.message = message;
					this.#publishFlow(flow);
				},
				onPrompt: prompt => this.#ask(flow, prompt),
				onManualCodeInput: PASTE_CODE_LOGIN_PROVIDERS.has(methodId)
					? signal => this.#ask(flow, { message: MANUAL_CODE_MESSAGE, secret: true }, signal)
					: undefined,
				onBrowserSession: (request, signal) => captureBrowserSession(request, signal),
			});
			if (flow.cancelled) return "Sign-in cancelled.";
			const saved = identity !== undefined;
			if (!saved) return `No credentials were saved for ${flow.title}.`;
			// A session switch aborts the flow, but a login that stored just before
			// that must not refresh or adopt on whatever session is active now.
			if (session.isDisposed || session.sessionManager.getSessionId() !== flow.workspaceSessionId) {
				return `Signed in to ${flow.title}.`;
			}
			try {
				await session.refreshAfterLogin(methodId);
				return `Signed in to ${flow.title}.`;
			} catch {
				return `Signed in to ${flow.title}. New models could not be loaded yet.`;
			}
		} catch (error) {
			if (flow.cancelled || flow.controller.signal.aborted || error instanceof LoginCancelledError) {
				return "Sign-in cancelled.";
			}
			// Provider errors can quote the submitted code or key; keep only the
			// error class for diagnostics and show a fixed sentence.
			logger.warn("Desktop provider sign-in failed", {
				method: methodId,
				error: error instanceof Error ? error.name : "unknown",
			});
			throw new Error(`Could not sign in to ${flow.title}.`);
		} finally {
			if (this.#flow === flow) {
				this.#flow = undefined;
				this.#publish(null);
			}
		}
	}

	/** One native gesture. Stale ids (an older flow or question) are ignored. */
	handle(action: DesktopAction): void {
		const flow = this.#flow;
		if (!flow || action.value !== flow.id) return;
		switch (action.kind) {
			case "provider-login-open": {
				const url = flow.launchUrl || flow.url;
				if (url) openPath(url);
				return;
			}
			case "provider-login-cancel":
				this.#abortFlow(flow);
				return;
			case "provider-login-input": {
				const pending = flow.prompts[0];
				if (!pending) return;
				const raw = action.answers[pending.prompt.id];
				if (raw === undefined || raw.length > MAX_ANSWER_LENGTH) return;
				const value = raw.trim();
				if (!pending.prompt.allowEmpty && value.length === 0) return;
				flow.prompts.shift();
				pending.detach();
				pending.resolve(value);
				this.#publishFlow(flow);
				return;
			}
			default:
				return;
		}
	}

	/** Drop the flow for a session switch or shutdown; never throws. */
	cancel(): void {
		this.#abortFlow(this.#flow);
	}

	#isCurrent(flow: LoginFlow): boolean {
		return this.#flow === flow && !flow.cancelled;
	}

	#publishFlow(flow: LoginFlow): void {
		if (!this.#isCurrent(flow)) return;
		const prompt = flow.prompts[0]?.prompt;
		this.#publish({
			id: flow.id,
			providerId: flow.providerId,
			title: flow.title,
			message: flow.message,
			url: flow.url,
			instructions: flow.instructions,
			...(prompt ? { prompt } : {}),
		});
	}

	#ask(flow: LoginFlow, question: OAuthPrompt, externalSignal?: AbortSignal): Promise<string> {
		if (!this.#isCurrent(flow)) {
			return Promise.reject(new LoginCancelledError("Sign-in cancelled"));
		}
		const prompt: DesktopProviderPrompt = {
			id: `${flow.id}:q${++flow.promptSequence}`,
			label: question.message,
			placeholder: question.placeholder ?? "",
			allowEmpty: question.allowEmpty === true,
			secret: question.secret === true,
		};
		const { promise, resolve, reject } = Promise.withResolvers<string>();
		const onAbort = (): void => {
			const index = flow.prompts.findIndex(candidate => candidate.prompt === prompt);
			if (index !== -1) flow.prompts.splice(index, 1);
			reject(new LoginCancelledError("Sign-in cancelled"));
			this.#publishFlow(flow);
		};
		const signal = externalSignal ?? flow.controller.signal;
		if (signal.aborted) {
			reject(new LoginCancelledError("Sign-in cancelled"));
			return promise;
		}
		signal.addEventListener("abort", onAbort, { once: true });
		flow.prompts.push({
			prompt,
			resolve: value => {
				signal.removeEventListener("abort", onAbort);
				resolve(value);
			},
			reject: error => {
				signal.removeEventListener("abort", onAbort);
				reject(error);
			},
			detach: () => signal.removeEventListener("abort", onAbort),
		});
		this.#publishFlow(flow);
		return promise;
	}

	#abortFlow(flow: LoginFlow | undefined): void {
		if (!flow || this.#flow !== flow) return;
		this.#flow = undefined;
		flow.cancelled = true;
		flow.controller.abort();
		for (const pending of flow.prompts.splice(0)) {
			pending.detach();
			pending.reject(new LoginCancelledError("Sign-in cancelled"));
		}
		this.#publish(null);
	}
}
