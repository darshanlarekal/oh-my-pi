import { beforeEach, describe, expect, it } from "bun:test";
import * as path from "node:path";
import { Agent } from "@oh-my-pi/pi-agent-core";
import { ModelRegistry } from "@oh-my-pi/pi-coding-agent/config/model-registry";
import { resolveExactModelIdentity } from "@oh-my-pi/pi-coding-agent/config/model-resolver";
import { Settings } from "@oh-my-pi/pi-coding-agent/config/settings";
import { AgentSession } from "@oh-my-pi/pi-coding-agent/session/agent-session";
import { AuthStorage } from "@oh-my-pi/pi-coding-agent/session/auth-storage";
import { SessionManager } from "@oh-my-pi/pi-coding-agent/session/session-manager";
import { getProjectAgentDir } from "@oh-my-pi/pi-utils";
import {
	applyDesktopPreference,
	readDesktopPreferences,
	readDesktopProjectPaths,
	rememberDesktopProject,
} from "../src/modes/desktop/settings";
import { useSettingsSandbox, writeYaml } from "./helpers/tcodingagen35-settings";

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
		run: (session: AgentSession, apply: (key: string, value: string) => Promise<void>) => Promise<void>,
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
			await run(active, (key, value) => applyDesktopPreference(settings, active, registry, key, value));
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
				defaultModelId: MODEL,
			});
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
			for (const key of ["colorScheme", "tabLayout", "steeringMode", "titleGenerator"]) {
				await expect(apply(key, "invalid")).rejects.toThrow("Invalid value");
			}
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
});
