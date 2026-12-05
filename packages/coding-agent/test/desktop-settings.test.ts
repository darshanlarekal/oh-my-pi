import { beforeEach, describe, expect, it } from "bun:test";
import * as path from "node:path";
import { Agent } from "@oh-my-pi/pi-agent-core";
import { ModelRegistry } from "@oh-my-pi/pi-coding-agent/config/model-registry";
import { resolveExactModelIdentity } from "@oh-my-pi/pi-coding-agent/config/model-resolver";
import { cfgDisabledProviders } from "@oh-my-pi/pi-coding-agent/config/model-settings";
import { Settings } from "@oh-my-pi/pi-coding-agent/config/settings";
import { AgentSession } from "@oh-my-pi/pi-coding-agent/session/agent-session";
import { AuthStorage } from "@oh-my-pi/pi-coding-agent/session/auth-storage";
import { SessionManager } from "@oh-my-pi/pi-coding-agent/session/session-manager";
import { getProjectAgentDir } from "@oh-my-pi/pi-utils";
import type { DesktopAction } from "../src/modes/desktop/binding";
import {
	applyDesktopBrowserPreference,
	applyDesktopPreference,
	applyDesktopProviderAction,
	readDesktopBrowserPreferences,
	readDesktopPreferences,
	readDesktopProjectPaths,
	readDesktopProviders,
	rememberDesktopProject,
} from "../src/modes/desktop/settings";
import { readYaml, useSettingsSandbox, writeYaml } from "./helpers/tcodingagen35-settings";

const MODEL = "anthropic/claude-sonnet-4-5";
const PINNED_MODEL = "anthropic/claude-sonnet-4-6";

describe("Desktop preferences", () => {
	const box = useSettingsSandbox();
	beforeEach(() => {
		delete process.env.PI_CONFIG_FILES;
	});

	const load = (options: Parameters<typeof Settings.loadIsolated>[0] = {}) =>
		Settings.loadIsolated({ cwd: box.cwd, agentDir: box.agentDir, ...options });

	async function withSession(
		settings: Settings,
		run: (
			session: AgentSession,
			apply: (key: string, value: string) => Promise<void>,
			registry: ModelRegistry,
			applyProvider: (action: DesktopAction) => Promise<string>,
		) => Promise<void>,
	): Promise<void> {
		const authStorage = await AuthStorage.create(box.path("auth.db"));
		let session: AgentSession | undefined;
		try {
			authStorage.keys.setRuntime("anthropic", "test-key");
			const registry = new ModelRegistry(authStorage, box.path("models.yml"), { settings });
			const defaultModel = settings.getModelRole("default");
			const model = defaultModel ? resolveExactModelIdentity(defaultModel, registry) : undefined;
			const active = new AgentSession({
				agent: new Agent({ initialState: { model }, steeringMode: "one-at-a-time" }),
				sessionManager: SessionManager.inMemory(box.cwd),
				settings,
				modelRegistry: registry,
			});
			session = active;
			await run(
				active,
				(key, value) => applyDesktopPreference(settings, active, registry, key, value),
				registry,
				action => applyDesktopProviderAction(action, active, registry),
			);
		} finally {
			await session?.dispose();
			authStorage.close();
		}
	}

	it("persists desktop and agent choices and prepares a session that has no model", async () => {
		const settings = await load();
		await withSession(settings, async (session, apply) => {
			expect(readDesktopPreferences(settings).tabLayout).toBe("side");
			expect(session.model).toBeUndefined();
			await apply("colorScheme", "dark");
			await apply("steeringMode", "all");
			expect(session.agent.getSteeringMode()).toBe("all");
			expect(readDesktopPreferences(settings).steeringMode).toBe("all");
			await apply("tabLayout", "inbox");
			expect(readDesktopPreferences(settings).tabLayout).toBe("inbox");
			await apply("tabLayout", "top");
			await apply("titleGenerator", "tiny");
			await apply("defaultModelId", MODEL);
			expect(session.agent.getSteeringMode()).toBe("all");
			expect(session.model?.id).toBe("claude-sonnet-4-5");
			expect(readDesktopPreferences(await load())).toEqual({
				colorScheme: "dark",
				tabLayout: "top",
				steeringMode: "all",
				titleGenerator: "tiny",
				titleModelId: "",
				defaultModelId: MODEL,
				followUpBehavior: "queue",
				keepPanelOpen: false,
				zoomPercent: 100,
				notifications: false,
				defaultWorktree: false,
				pinchToZoom: false,
				wrapCode: false,
				questionSubmit: "enter",
			});
		});
	});

	it("persists a title-only model, rejects unavailable models, and restores automatic titling", async () => {
		const settings = await load();
		await withSession(settings, async (session, apply) => {
			await apply("defaultModelId", MODEL);
			const titleModel = "anthropic/claude-haiku-4-5";
			await apply("titleModelId", titleModel);
			await expect(apply("titleModelId", "fixture/missing")).rejects.toThrow("not available");
			expect(readDesktopPreferences(await load()).titleModelId).toBe(titleModel);
			expect(session.model?.id).toBe("claude-sonnet-4-5");
			await apply("titleModelId", "");
			expect(readDesktopPreferences(await load()).titleModelId).toBe("");
		});
	});

	it("persists the browser tool and link choices for the active profile", async () => {
		const settings = await load();
		await applyDesktopBrowserPreference(settings, { kind: "browser-tool", value: "false", answers: {} });
		await applyDesktopBrowserPreference(settings, { kind: "browser-open-links", value: "false", answers: {} });
		expect(readDesktopBrowserPreferences(await load())).toEqual({ toolEnabled: false, openLinks: false });
		expect(readDesktopBrowserPreferences(Settings.isolated())).toEqual({ toolEnabled: true, openLinks: true });
	});

	it("persists each desktop behavior and appearance choice", async () => {
		const settings = await load();
		await withSession(settings, async (_session, apply) => {
			await apply("followUpBehavior", "steer");
			await apply("keepPanelOpen", "true");
			await apply("zoomPercent", "125");
			await apply("notifications", "true");
			await apply("defaultWorktree", "true");
			await apply("pinchToZoom", "true");
			await apply("wrapCode", "true");
			await apply("questionSubmit", "mod-enter");
			expect(readDesktopPreferences(settings)).toMatchObject({
				followUpBehavior: "steer",
				keepPanelOpen: true,
				zoomPercent: 125,
				notifications: true,
				defaultWorktree: true,
				pinchToZoom: true,
				questionSubmit: "mod-enter",
			});
		});
		expect(readDesktopPreferences(await load())).toMatchObject({
			followUpBehavior: "steer",
			keepPanelOpen: true,
			zoomPercent: 125,
			notifications: true,
			defaultWorktree: true,
			pinchToZoom: true,
			wrapCode: true,
			questionSubmit: "mod-enter",
		});
	});

	it("changes one saved preference without dropping the others", async () => {
		const project = box.path("saved-project");
		await writeYaml(box.configPath, {
			desktop: {
				colorScheme: "light",
				tabLayout: "top",
				followUpBehavior: "steer",
				keepPanelOpen: true,
				zoomPercent: 110,
				notifications: true,
				defaultWorktree: true,
				pinchToZoom: true,
				projectPaths: [project],
			},
			steeringMode: "all",
			title: { generator: "tiny" },
			modelRoles: { default: MODEL },
		});
		const settings = await load();
		await withSession(settings, async (_session, apply) => {
			await apply("zoomPercent", "150");
		});
		const saved = await readYaml(box.configPath);
		expect(saved).toMatchObject({
			desktop: {
				colorScheme: "light",
				tabLayout: "top",
				followUpBehavior: "steer",
				keepPanelOpen: true,
				zoomPercent: 150,
				notifications: true,
				defaultWorktree: true,
				pinchToZoom: true,
				projectPaths: [project],
			},
			steeringMode: "all",
			title: { generator: "tiny" },
			modelRoles: { default: MODEL },
		});
		expect(readDesktopPreferences(await load())).toMatchObject({
			colorScheme: "light",
			tabLayout: "top",
			followUpBehavior: "steer",
			keepPanelOpen: true,
			zoomPercent: 150,
			notifications: true,
			defaultWorktree: true,
			pinchToZoom: true,
			defaultModelId: MODEL,
		});
	});

	it("rejects invalid selections without replacing saved values", async () => {
		await writeYaml(box.configPath, {
			desktop: { colorScheme: "light", tabLayout: "top" },
			steeringMode: "all",
			title: { generator: "tiny" },
			modelRoles: { default: MODEL },
		});
		const settings = await load();
		const previous = readDesktopPreferences(settings);
		await withSession(settings, async (_session, apply) => {
			for (const key of [
				"colorScheme",
				"tabLayout",
				"steeringMode",
				"titleGenerator",
				"followUpBehavior",
				"questionSubmit",
			]) {
				await expect(apply(key, "invalid")).rejects.toThrow("Invalid value");
			}
			for (const key of ["keepPanelOpen", "notifications", "defaultWorktree", "pinchToZoom"]) {
				await expect(apply(key, "invalid")).rejects.toThrow("Invalid boolean value");
			}
			await expect(apply("zoomPercent", "200")).rejects.toThrow("Zoom must be between 80% and 150%");
			await expect(apply("missing", "on")).rejects.toThrow("Unknown desktop preference");
			await expect(apply("defaultModelId", "anthropic/unknown")).rejects.toThrow("not available");
			await expect(apply("defaultModelId", "")).rejects.toThrow("Choose an available model");
		});
		expect(readDesktopPreferences(settings)).toEqual(previous);
		expect(readDesktopPreferences(await load())).toEqual(previous);
	});

	it("saves profile choices without replacing project, overlay or CLI settings", async () => {
		await writeYaml(path.join(getProjectAgentDir(box.cwd), "config.yml"), { steeringMode: "one-at-a-time" });
		const overlay = box.path("overlay.yml");
		await writeYaml(overlay, { desktop: { colorScheme: "light" } });
		const settings = await load({ configFiles: [overlay], overrides: { "modelRoles.default": PINNED_MODEL } });
		await withSession(settings, async (session, apply) => {
			await expect(apply("steeringMode", "all")).rejects.toThrow("the project config");
			await expect(apply("colorScheme", "dark")).rejects.toThrow("a config overlay");
			await expect(apply("defaultModelId", MODEL)).rejects.toThrow("a runtime override");
			expect(readDesktopPreferences(settings)).toMatchObject({
				steeringMode: "one-at-a-time",
				colorScheme: "light",
				defaultModelId: PINNED_MODEL,
			});
			expect(session.model?.id).toBe("claude-sonnet-4-6");
		});
		expect(readDesktopPreferences(await load({ cwd: box.path("another-project") }))).toMatchObject({
			steeringMode: "all",
			colorScheme: "dark",
			defaultModelId: MODEL,
		});
	});

	it("remembers each directory once in insertion order across settings scopes", async () => {
		const first = box.path("first");
		const second = box.path("second");
		await writeYaml(path.join(getProjectAgentDir(box.cwd), "config.yml"), {
			desktop: { projectPaths: [box.path("project-supplied")] },
		});
		const settings = await load();
		await rememberDesktopProject(settings, first);
		await rememberDesktopProject(settings, second);
		await rememberDesktopProject(settings, first);
		expect(readDesktopProjectPaths(await load())).toEqual([first, second]);
		expect(readDesktopProjectPaths(await load({ cwd: second }))).toEqual([first, second]);
	});

	it("offers a first API key for a disconnected catalog provider", async () => {
		const settings = await load();
		await withSession(settings, async (_session, _apply, registry, applyProvider) => {
			const providers = readDesktopProviders(settings, registry);
			expect(providers.some(provider => provider.id === "openai")).toBe(true);
			expect(providers.find(provider => provider.id === "github-copilot")?.canSetKey ?? false).toBe(false);
			const target = providers.find(provider => !provider.connected && provider.canSetKey);
			expect(target).toBeDefined();
			if (!target) return;
			const secret = `sk-first-key-${target.id}`;
			const message = await applyProvider({
				kind: "provider-key",
				value: target.id,
				answers: { value: secret },
			});
			expect(message).not.toContain(secret);
			const after = readDesktopProviders(settings, registry).find(provider => provider.id === target.id);
			expect(after?.hasStoredKey).toBe(true);
			expect(after?.connected).toBe(true);
		});
	});

	it("saves and removes a stored API key without returning it to the window", async () => {
		const secret = "sk-desktop-test-secret-123";
		const settings = await load();
		await withSession(settings, async (_session, _apply, registry, applyProvider) => {
			const before = readDesktopProviders(settings, registry).find(provider => provider.id === "anthropic");
			expect(before).toBeDefined();
			expect(before?.connected).toBe(true);
			expect(before?.enabled).toBe(true);
			expect(before?.hasStoredKey).toBe(false);
			expect(before?.canSetKey).toBe(true);

			const saved = await applyProvider({
				kind: "provider-key",
				value: "anthropic",
				answers: { value: `  ${secret}  ` },
			});
			expect(saved).toContain("Anthropic");
			expect(saved).not.toContain(secret);
			expect(
				registry.authStorage.credentials
					.list("anthropic")
					.some(row => row.credential.type === "api_key" && row.credential.key === secret),
			).toBe(true);
			expect(
				readDesktopProviders(settings, registry).find(provider => provider.id === "anthropic")?.hasStoredKey,
			).toBe(true);

			const removed = await applyProvider({
				kind: "provider-remove-key",
				value: "anthropic",
				answers: { value: "true" },
			});
			expect(removed).toContain("Anthropic");
			expect(removed).not.toContain(secret);
			expect(registry.authStorage.credentials.list("anthropic").some(row => row.credential.type === "api_key")).toBe(
				false,
			);
			expect(
				readDesktopProviders(settings, registry).find(provider => provider.id === "anthropic")?.hasStoredKey,
			).toBe(false);
		});
	});

	it("removing a stored key keeps another provider sign-in", async () => {
		const settings = await load();
		await withSession(settings, async (_session, _apply, registry, applyProvider) => {
			await registry.authStorage.credentials.set("anthropic", [
				{
					type: "oauth",
					access: "oauth-access",
					refresh: "oauth-refresh",
					expires: Date.now() + 60_000,
				},
				{ type: "api_key", key: "stored-desktop-key" },
			]);
			const provider = readDesktopProviders(settings, registry).find(candidate => candidate.id === "anthropic");
			expect(provider?.connected).toBe(true);
			expect(provider?.hasStoredKey).toBe(true);
			// A stored subscription no longer hides the independent API-key path.
			expect(provider?.canSetKey).toBe(true);
			const replacement = "sk-alongside-oauth";
			const saved = await applyProvider({
				kind: "provider-key",
				value: "anthropic",
				answers: { value: replacement },
			});
			expect(saved).not.toContain(replacement);
			const withBoth = registry.authStorage.credentials.list("anthropic");
			expect(withBoth.some(row => row.credential.type === "oauth")).toBe(true);
			expect(withBoth.some(row => row.credential.type === "api_key" && row.credential.key === replacement)).toBe(
				true,
			);
			await applyProvider({ kind: "provider-remove-key", value: "anthropic", answers: { value: "true" } });
			const rows = registry.authStorage.credentials.list("anthropic");
			expect(rows.some(row => row.credential.type === "oauth")).toBe(true);
			expect(rows.some(row => row.credential.type === "api_key")).toBe(false);
			expect(
				readDesktopProviders(settings, registry).find(candidate => candidate.id === "anthropic")?.hasStoredKey,
			).toBe(false);
		});
	});

	it("persists a provider switch and keeps unrelated preferences", async () => {
		const settings = await load();
		await withSession(settings, async (_session, apply, registry, applyProvider) => {
			await apply("colorScheme", "dark");
			const disabled = await applyProvider({
				kind: "provider-enabled",
				value: "anthropic",
				answers: { value: "false" },
			});
			expect(disabled).toContain("Disabled");
			expect(cfgDisabledProviders.get(settings)).toContain("anthropic");
			expect(readDesktopProviders(settings, registry).find(provider => provider.id === "anthropic")?.enabled).toBe(
				false,
			);
			expect(cfgDisabledProviders.get(await load())).toContain("anthropic");

			const enabled = await applyProvider({
				kind: "provider-enabled",
				value: "anthropic",
				answers: { value: "true" },
			});
			expect(enabled).toContain("Enabled");
			expect(cfgDisabledProviders.get(settings)).not.toContain("anthropic");
			expect(readDesktopPreferences(settings).colorScheme).toBe("dark");
		});
	});

	it("lists exact sign-in aliases under the provider they authenticate", async () => {
		const settings = await load();
		await withSession(settings, async (_session, _apply, registry) => {
			const providers = readDesktopProviders(settings, registry);
			const anthropic = providers.find(provider => provider.id === "anthropic");
			const methodIds = anthropic?.loginMethods.map(method => method.id) ?? [];
			expect(methodIds).toContain("anthropic-long-lived");
			expect(methodIds).toContain("anthropic");
			expect(new Set(methodIds).size).toBe(methodIds.length);
			expect(anthropic?.loginMethods.find(method => method.id === "anthropic-long-lived")?.label).toContain(
				"1-year",
			);
			// An alias authenticates the base provider; it is not a second row.
			expect(providers.some(provider => provider.id === "anthropic-long-lived")).toBe(false);
			const codex = providers.find(provider => provider.id === "openai-codex");
			expect(codex?.loginMethods.map(method => method.id)).toContain("openai-codex-device");
		});
	});

	it("keeps an extension-only login alias under its credential provider", async () => {
		const settings = await load();
		await withSession(settings, async (_session, _apply, registry) => {
			const id = "desktop-fixture-sign-in-alias";
			const provider = "desktop-fixture-credential-target";
			registry.registerProvider(
				id,
				{ oauth: { name: "Fixture device sign-in", storeCredentialsAs: provider, login: async () => "token" } },
				"ext://desktop-fixture-sign-in-alias",
			);
			try {
				const providers = readDesktopProviders(settings, registry);
				expect(providers.find(row => row.id === provider)?.loginMethods.map(method => method.id)).toContain(id);
				expect(providers.find(row => row.id === id)).toBeUndefined();
			} finally {
				registry.unregisterProvider(id);
			}
		});
	});

	it("distinguishes saved keys from providers without available models", async () => {
		const settings = await load();
		await withSession(settings, async (_session, _apply, registry, applyProvider) => {
			const disconnected = readDesktopProviders(settings, registry).find(provider => provider.id === "openai");
			expect(disconnected).toMatchObject({
				connected: false,
				canSetKey: true,
				source: "",
				loginMethods: [],
				accounts: [],
			});
			const local = readDesktopProviders(settings, registry).find(provider => provider.id === "local");
			// A keyless local endpoint without an actually available model is not reachable.
			expect(local?.connected).toBe(false);
			expect(local?.notice).toBe("No models are available yet.");
			expect(local?.canSetKey).toBe(false);

			await applyProvider({ kind: "provider-key", value: "openai", answers: { value: "sk-openai-desktop" } });
			const configured = readDesktopProviders(settings, registry).find(provider => provider.id === "openai");
			expect(configured?.connected).toBe(true);
			expect(configured?.notice).toBe("");
			expect(configured?.source).toMatch(/credential store/i);
			expect(configured?.source).not.toMatch(/auth\.db|cred \d|sk-openai-desktop/);
		});
	});

	it("pins and removes exact stored OAuth accounts without touching the key", async () => {
		const settings = await load();
		await withSession(settings, async (session, apply, registry, applyProvider) => {
			await apply("defaultModelId", MODEL);
			const auth = registry.authStorage;
			// The shared fixture injects a runtime --api-key; drop it so the stored
			// OAuth accounts are the session's real credential source.
			auth.keys.removeRuntime("anthropic");
			await auth.credentials.set("anthropic", [
				{
					type: "oauth",
					access: "first-access",
					refresh: "first-refresh",
					expires: Date.now() + 3_600_000,
					email: "first@example.test",
					accountId: "account-first",
				},
				{
					type: "oauth",
					access: "second-access",
					refresh: "second-refresh",
					expires: Date.now() + 3_600_000,
					email: "second@example.test",
					accountId: "account-second",
				},
				{ type: "api_key", key: "independent-desktop-key" },
			]);
			const oauthRows = auth.credentials.list("anthropic").filter(row => row.credential.type === "oauth");
			expect(oauthRows).toHaveLength(2);
			const [first, second] = oauthRows;
			if (!first || !second) return;

			const before = readDesktopProviders(settings, registry, session.sessionId, session.model?.provider).find(
				provider => provider.id === "anthropic",
			);
			expect(before?.accounts.map(account => account.id)).toEqual([String(first.id), String(second.id)]);
			expect(before?.accounts.every(account => account.canUse && !account.active)).toBe(true);
			expect(before?.accounts[0]?.label).toContain("first@example.test");

			const pinned = await applyProvider({
				kind: "provider-use-account",
				value: "anthropic",
				answers: { accountId: String(first.id) },
			});
			expect(pinned).toContain("Anthropic");
			expect(pinned).not.toContain("first-access");
			const active = auth.oauth.accounts("anthropic", session.sessionId).find(account => account.active);
			expect(active?.credentialId).toBe(first.id);
			const afterPin = readDesktopProviders(settings, registry, session.sessionId, session.model?.provider).find(
				provider => provider.id === "anthropic",
			);
			expect(afterPin?.accounts.find(account => account.id === String(first.id))?.active).toBe(true);

			await applyProvider({
				kind: "provider-remove-account",
				value: "anthropic",
				answers: { accountId: String(second.id) },
			});
			const remaining = auth.credentials.list("anthropic");
			expect(remaining.some(row => row.id === second.id)).toBe(false);
			expect(remaining.some(row => row.id === first.id)).toBe(true);
			expect(
				remaining.some(
					row => row.credential.type === "api_key" && row.credential.key === "independent-desktop-key",
				),
			).toBe(true);
			// Any stored-row change clears this provider's session affinity upstream;
			// the next resolve re-ranks, never silently handing the slot to a sibling.
			expect(auth.oauth.accounts("anthropic", session.sessionId).some(account => account.active)).toBe(false);

			// Removing the pinned account leaves no pin behind either.
			await applyProvider({
				kind: "provider-remove-account",
				value: "anthropic",
				answers: { accountId: String(first.id) },
			});
			expect(auth.oauth.accounts("anthropic", session.sessionId).some(account => account.active)).toBe(false);
			expect(auth.credentials.list("anthropic").some(row => row.credential.type === "api_key")).toBe(true);
		});
	});

	it("rejects an account for another provider and a stale account id", async () => {
		const settings = await load();
		await withSession(settings, async (session, apply, registry, applyProvider) => {
			await apply("defaultModelId", MODEL);
			await registry.authStorage.credentials.set("openai", [
				{
					type: "oauth",
					access: "openai-access",
					refresh: "openai-refresh",
					expires: Date.now() + 3_600_000,
					email: "openai@example.test",
				},
			]);
			const openaiRow = registry.authStorage.credentials.list("openai")[0];
			expect(openaiRow).toBeDefined();
			await expect(
				applyProvider({
					kind: "provider-use-account",
					value: "openai",
					answers: { accountId: String(openaiRow?.id) },
				}),
			).rejects.toThrow("Switch to a model from OpenAI");
			await expect(
				applyProvider({ kind: "provider-use-account", value: "anthropic", answers: { accountId: "missing" } }),
			).rejects.toThrow("no longer stored");
			expect(session.model?.provider).toBe("anthropic");
		});
	});

	it("rejects provider actions for unknown ids without echoing input", async () => {
		const secret = "sk-never-print-this";
		const settings = await load();
		await withSession(settings, async (_session, _apply, _registry, applyProvider) => {
			try {
				await applyProvider({ kind: "provider-key", value: "unknown-provider", answers: { value: secret } });
				throw new Error("expected the unknown provider to be rejected");
			} catch (error) {
				const message = error instanceof Error ? error.message : String(error);
				expect(message).toContain("not available");
				expect(message).not.toContain(secret);
			}
			await expect(
				applyProvider({ kind: "provider-key", value: "anthropic", answers: { value: "   " } }),
			).rejects.toThrow("Enter an API key");
			await expect(
				applyProvider({ kind: "provider-enabled", value: "anthropic", answers: { value: "maybe" } }),
			).rejects.toThrow("Choose whether the provider is enabled");
			await expect(
				applyProvider({ kind: "provider-remove-key", value: "anthropic", answers: { value: "true" } }),
			).rejects.toThrow("no stored API key");
		});
	});
});
