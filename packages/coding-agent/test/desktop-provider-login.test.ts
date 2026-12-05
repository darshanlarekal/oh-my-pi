import { afterEach, beforeEach, describe, expect, it } from "bun:test";
import { Agent } from "@oh-my-pi/pi-agent-core";
import { LoginCancelledError } from "@oh-my-pi/pi-ai/error";
import { registerOAuthProvider, unregisterOAuthProvider } from "@oh-my-pi/pi-ai/oauth";
import type { OAuthCredentials, OAuthLoginCallbacks } from "@oh-my-pi/pi-ai/oauth/types";
import { ModelRegistry } from "@oh-my-pi/pi-coding-agent/config/model-registry";
import { Settings } from "@oh-my-pi/pi-coding-agent/config/settings";
import { AgentSession } from "@oh-my-pi/pi-coding-agent/session/agent-session";
import { AuthStorage } from "@oh-my-pi/pi-coding-agent/session/auth-storage";
import { SessionManager } from "@oh-my-pi/pi-coding-agent/session/session-manager";
import type { DesktopAction, DesktopProviderLogin as DesktopProviderLoginPayload } from "../src/modes/desktop/binding";
import { DesktopProviderLogin } from "../src/modes/desktop/provider-login";
import { readDesktopProviders } from "../src/modes/desktop/settings";
import { useSettingsSandbox } from "./helpers/tcodingagen35-settings";

const TEST_METHOD = "desktop-test-signin";
const AUTH_URL = "https://sign-in.example.test/authorize";
const DEVICE_INSTRUCTIONS = "Enter code: WXYZ-9876";
const ANSWER = "pasted-authorization-code";

function credential(email: string, extra: Partial<OAuthCredentials> = {}): OAuthCredentials {
	return {
		access: `access-${email}`,
		refresh: `refresh-${email}`,
		expires: Date.now() + 3_600_000,
		email,
		...extra,
	};
}

describe("Desktop provider login", () => {
	const box = useSettingsSandbox();
	let settings: Settings;
	let authStorage: AuthStorage;
	let registry: ModelRegistry;
	let session: AgentSession;
	let controller: DesktopProviderLogin;
	let published: (DesktopProviderLoginPayload | null)[];
	let waiters: {
		predicate: (login: DesktopProviderLoginPayload) => boolean;
		resolve: (login: DesktopProviderLoginPayload) => void;
	}[];

	beforeEach(async () => {
		settings = await Settings.loadIsolated({ cwd: box.cwd, agentDir: box.agentDir });
		authStorage = await AuthStorage.create(box.path("auth.db"));
		registry = new ModelRegistry(authStorage, box.path("models.yml"), { settings });
		session = new AgentSession({
			agent: new Agent({ initialState: {}, steeringMode: "one-at-a-time" }),
			sessionManager: SessionManager.inMemory(box.cwd),
			settings,
			modelRegistry: registry,
		});
		published = [];
		waiters = [];
		controller = new DesktopProviderLogin(session, login => {
			published.push(login);
			if (login === null) return;
			for (const waiter of waiters.splice(0)) {
				if (waiter.predicate(login)) waiter.resolve(login);
				else waiters.push(waiter);
			}
		});
	});

	afterEach(async () => {
		controller.cancel();
		unregisterOAuthProvider(TEST_METHOD);
		await session.dispose();
		authStorage.close();
	});

	const register = (login: (callbacks: OAuthLoginCallbacks) => Promise<OAuthCredentials | string>): void => {
		registerOAuthProvider({ id: TEST_METHOD, name: "Desktop Test Sign-in", login });
	};

	const waitForLogin = (
		predicate: (login: DesktopProviderLoginPayload) => boolean,
	): Promise<DesktopProviderLoginPayload> => {
		const found = published.findLast(login => login !== null && predicate(login));
		if (found) return Promise.resolve(found);
		const { promise, resolve } = Promise.withResolvers<DesktopProviderLoginPayload>();
		waiters.push({ predicate, resolve });
		return promise;
	};

	const input = (login: DesktopProviderLoginPayload, value: string): DesktopAction => ({
		kind: "provider-login-input",
		value: login.id,
		answers: { [login.prompt?.id ?? ""]: value },
	});

	it("publishes the URL, instructions and one masked question, then stores the account", async () => {
		register(async callbacks => {
			callbacks.onAuth({ url: AUTH_URL, instructions: DEVICE_INSTRUCTIONS });
			const answer = await callbacks.onPrompt({
				message: "Paste the authorization code",
				placeholder: "ABC-123",
				secret: true,
			});
			if (answer !== ANSWER) throw new Error(`the submitted code was ${answer}`);
			return credential("desktop@example.test", { accountId: "account-desktop" });
		});

		const started = controller.start(TEST_METHOD);
		const login = await waitForLogin(candidate => candidate.prompt !== undefined);
		expect(login).toMatchObject({
			providerId: TEST_METHOD,
			title: "Desktop Test Sign-in",
			url: AUTH_URL,
			instructions: DEVICE_INSTRUCTIONS,
			prompt: {
				label: "Paste the authorization code",
				placeholder: "ABC-123",
				allowEmpty: false,
				secret: true,
			},
		});
		expect(JSON.stringify(published)).not.toContain(ANSWER);

		// A stale question id is ignored; the visible question stays open.
		controller.handle({
			kind: "provider-login-input",
			value: login.id,
			answers: { "stale-question": ANSWER },
		});
		let settled = false;
		void started.then(() => {
			settled = true;
		});
		await Promise.resolve();
		expect(settled).toBe(false);

		controller.handle(input(login, ANSWER));
		const message = await started;
		expect(message).toContain("Signed in to Desktop Test Sign-in");
		expect(published.at(-1)).toBeNull();
		expect(JSON.stringify(published)).not.toContain(ANSWER);

		const rows = authStorage.credentials.list(TEST_METHOD);
		expect(rows).toHaveLength(1);
		expect(rows[0]?.credential).toMatchObject({ type: "oauth", email: "desktop@example.test" });
		const provider = readDesktopProviders(settings, registry, session.sessionId, session.model?.provider).find(
			candidate => candidate.id === TEST_METHOD,
		);
		// A stored login alone is not verified reachable: this test method has no
		// model in the catalog, so the row explains the next step.
		expect(provider?.connected).toBe(false);
		expect(provider?.notice).toContain("no models are available yet");
		expect(provider?.hasStoredKey).toBe(false);
		expect(provider?.loginMethods.map(method => method.id)).toEqual([TEST_METHOD]);
		expect(provider?.accounts).toHaveLength(1);
		expect(provider?.accounts[0]?.label).toContain("desktop@example.test");
		expect(provider?.accounts[0]?.id).toBe(String(rows[0]?.id));
		expect(JSON.stringify(provider)).not.toContain("access-desktop@example.test");
	});

	it("cancels on a matching flow id and leaves no credential behind", async () => {
		register(async callbacks => {
			callbacks.onAuth({ url: AUTH_URL });
			const { promise, reject } = Promise.withResolvers<OAuthCredentials>();
			const cancel = (): void => reject(new LoginCancelledError());
			if (callbacks.signal?.aborted) cancel();
			else callbacks.signal?.addEventListener("abort", cancel, { once: true });
			return await promise;
		});

		const started = controller.start(TEST_METHOD);
		const login = await waitForLogin(candidate => candidate.url === AUTH_URL);
		controller.handle({ kind: "provider-login-cancel", value: login.id, answers: {} });
		expect(await started).toBe("Sign-in cancelled.");
		expect(published.at(-1)).toBeNull();
		expect(authStorage.credentials.list(TEST_METHOD)).toHaveLength(0);
		// A later gesture for the closed flow stays harmless.
		controller.handle(input(login, ANSWER));
	});

	it("publishes only web authorization links for copy and open", async () => {
		let nextUrl = "";
		register(async callbacks => {
			callbacks.onAuth({ url: nextUrl, instructions: "Keep this instruction" });
			const { promise, reject } = Promise.withResolvers<OAuthCredentials>();
			const cancel = (): void => reject(new LoginCancelledError());
			if (callbacks.signal?.aborted) cancel();
			else callbacks.signal?.addEventListener("abort", cancel, { once: true });
			return await promise;
		});

		const cases: [string, string][] = [
			["https://sign-in.example.test/authorize?state=1", "https://sign-in.example.test/authorize?state=1"],
			["http://127.0.0.1:43123/login", "http://127.0.0.1:43123/login"],
			["http://localhost:1455/callback", "http://localhost:1455/callback"],
			["http://[::1]:1455/callback", "http://[::1]:1455/callback"],
			["http://sign-in.example.test/authorize", ""],
			["https://user:secret@sign-in.example.test/authorize", ""],
			["file:///etc/passwd", ""],
			["javascript:alert(document.cookie)", ""],
			["not a url", ""],
		];
		const seen = new Set<string>();
		for (const [given, expected] of cases) {
			nextUrl = given;
			const started = controller.start(TEST_METHOD);
			const login = await waitForLogin(
				candidate => !seen.has(candidate.id) && candidate.instructions === "Keep this instruction",
			);
			seen.add(login.id);
			expect(login.url).toBe(expected);
			expect(login.instructions).toBe("Keep this instruction");
			controller.handle({ kind: "provider-login-cancel", value: login.id, answers: {} });
			expect(await started).toBe("Sign-in cancelled.");
		}
	});

	it("guards stale flow and question ids when a newer flow starts", async () => {
		register(async callbacks => {
			callbacks.onAuth({ url: AUTH_URL });
			const answer = await callbacks.onPrompt({ message: "Paste the authorization code", secret: true });
			return credential(`${answer}@example.test`);
		});

		const first = controller.start(TEST_METHOD);
		const firstLogin = await waitForLogin(candidate => candidate.prompt !== undefined);
		const second = controller.start(TEST_METHOD);
		const secondLogin = await waitForLogin(
			candidate => candidate.prompt !== undefined && candidate.id !== firstLogin.id,
		);
		expect(await first).toBe("Sign-in cancelled.");

		controller.handle({ kind: "provider-login-cancel", value: firstLogin.id, answers: {} });
		controller.handle(input(firstLogin, "stale-answer"));
		let settled = false;
		void second.then(() => {
			settled = true;
		});
		await Promise.resolve();
		expect(settled).toBe(false);

		controller.handle(input(secondLogin, "second-answer"));
		const message = await second;
		expect(message).toContain("Signed in to Desktop Test Sign-in");
		expect(published.at(-1)).toBeNull();
		const rows = authStorage.credentials.list(TEST_METHOD);
		expect(rows).toHaveLength(1);
		expect(rows[0]?.credential).toMatchObject({ type: "oauth", email: "second-answer@example.test" });
	});

	it("does not refresh or adopt a session that was replaced while signing in", async () => {
		const gate = Promise.withResolvers<void>();
		register(async callbacks => {
			callbacks.onAuth({ url: AUTH_URL });
			await gate.promise;
			return credential("late@example.test");
		});

		const started = controller.start(TEST_METHOD);
		await waitForLogin(candidate => candidate.url === AUTH_URL);
		await session.dispose();
		gate.resolve();
		expect(await started).toBe("Signed in to Desktop Test Sign-in.");
		expect(published.at(-1)).toBeNull();
		expect(authStorage.credentials.list(TEST_METHOD)).toHaveLength(1);
	});

	it("refuses to start on a closed workspace session", async () => {
		await session.dispose();
		await expect(controller.start(TEST_METHOD)).rejects.toThrow("Close and reopen the workspace");
	});
});
