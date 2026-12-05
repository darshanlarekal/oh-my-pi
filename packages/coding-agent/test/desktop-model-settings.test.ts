import { beforeEach, describe, expect, it, vi } from "bun:test";
import * as path from "node:path";
import { ModelRegistry } from "@oh-my-pi/pi-coding-agent/config/model-registry";
import { cfgEnabledModels } from "@oh-my-pi/pi-coding-agent/config/model-settings";
import { Settings } from "@oh-my-pi/pi-coding-agent/config/settings";
import { getProjectAgentDir } from "@oh-my-pi/pi-utils";
import {
	applyDesktopModelFavorite,
	applyDesktopModelVisibility,
	isDesktopModelHidden,
	readDesktopModels,
} from "../src/modes/desktop/models";
import { createInMemoryAuthStorage } from "./helpers/agent-session-setup";
import { useSettingsSandbox, writeYaml } from "./helpers/tcodingagen35-settings";

const ALPHA = "fixture-alpha/shared/model";
const BETA = "fixture-beta/shared/model";

describe("Desktop model picker visibility", () => {
	const box = useSettingsSandbox();
	beforeEach(() => {
		delete process.env.PI_CONFIG_FILES;
	});
	const load = () => Settings.loadIsolated({ cwd: box.cwd, agentDir: box.agentDir });

	async function withRegistry(run: (registry: ModelRegistry, settings: Settings) => Promise<void>): Promise<void> {
		const settings = await load();
		const modelsPath = box.path("models.yml");
		const provider = {
			baseUrl: "http://127.0.0.1:1/v1",
			api: "openai-completions",
			auth: "none",
			models: [{ id: "shared/model", name: "Shared Model", contextWindow: 8192, maxTokens: 2048 }],
		};
		await writeYaml(modelsPath, {
			providers: {
				"fixture-alpha": {
					...provider,
					models: [...provider.models, { ...provider.models[0], id: "another/model" }],
				},
				"fixture-beta": provider,
				"fixture-config-only": { baseUrl: "http://127.0.0.1:1/v1", api: "openai-completions" },
			},
		});
		const storage = createInMemoryAuthStorage();
		try {
			await run(new ModelRegistry(storage, modelsPath, { settings, cacheDbPath: box.path("models.db") }), settings);
		} finally {
			storage.close();
		}
	}

	it("hides only the exact routed model, persistently, without changing OMP's model scope", async () => {
		await writeYaml(box.configPath, { enabledModels: [ALPHA] });
		await withRegistry(async (registry, settings) => {
			await applyDesktopModelVisibility(settings, registry, {
				kind: "model-visibility",
				value: ALPHA,
				answers: { value: "false" },
			});
			const reopened = await load();
			const rows = readDesktopModels(reopened, registry).filter(row => row.id === ALPHA || row.id === BETA);
			expect(rows.map(({ id, providerId, hidden }) => [id, providerId, hidden])).toEqual([
				[ALPHA, "fixture-alpha", true],
				[BETA, "fixture-beta", false],
			]);
			expect(cfgEnabledModels.get(reopened)).toEqual([ALPHA]);
			await applyDesktopModelVisibility(reopened, registry, {
				kind: "model-visibility-reset",
				value: "",
				answers: {},
			});
			expect(isDesktopModelHidden(await load(), ALPHA)).toBe(false);
		});
	});

	it("saves favorites by full model identity, independently of visibility", async () => {
		await withRegistry(async (registry, settings) => {
			const save = (value: string, favorite: boolean) =>
				applyDesktopModelFavorite(settings, registry, {
					kind: "model-favorite",
					value,
					answers: { value: String(favorite) },
				});
			await save(ALPHA, true);
			await expect(save("fixture/missing", true)).rejects.toThrow("no longer available");
			await applyDesktopModelVisibility(settings, registry, {
				kind: "model-visibility",
				value: ALPHA,
				answers: { value: "false" },
			});
			const rows = readDesktopModels(await load(), registry);
			expect(rows.find(row => row.id === ALPHA)).toMatchObject({ favorite: true, hidden: true });
			expect(rows.find(row => row.id === BETA)).toMatchObject({ favorite: false, hidden: false });
			await save(ALPHA, false);
			expect(readDesktopModels(await load(), registry).find(row => row.id === ALPHA)?.favorite).toBe(false);
		});
	});

	it("never labels an unknown price or a metered credit rate as free", async () => {
		await withRegistry(async (registry, settings) => {
			const model = registry.getAvailable().find(model => model.provider === "fixture-alpha")!;
			const getAvailable = vi
				.spyOn(registry, "getAvailable")
				.mockReturnValue([
					model,
					{ ...model, id: "no-cost", pricingStatus: "free" },
					{ ...model, id: "credits", pricingStatus: "free", factoryDroidCredits: 1 },
				]);
			try {
				const rows = readDesktopModels(settings, registry);
				expect(rows.filter(row => row.free).map(row => row.id)).toEqual(["fixture-alpha/no-cost"]);
			} finally {
				getAvailable.mockRestore();
			}
		});
	});

	it("keeps profile visibility independent of project settings and rejects missing models", async () => {
		await writeYaml(path.join(getProjectAgentDir(box.cwd), "config.yml"), { desktop: { hiddenModels: [BETA] } });
		await withRegistry(async (registry, settings) => {
			expect(readDesktopModels(settings, registry).find(row => row.id === BETA)?.hidden).toBe(false);
			await expect(
				applyDesktopModelVisibility(settings, registry, {
					kind: "model-visibility",
					value: "fixture-beta/missing/model",
					answers: { value: "false" },
				}),
			).rejects.toThrow("no longer available");
			expect(isDesktopModelHidden(await load(), "fixture-beta/missing/model")).toBe(false);
		});
	});

	it("changes a whole provider without changing an identically named model in another provider", async () => {
		const other = "fixture-alpha/another/model";
		await writeYaml(box.configPath, {
			desktop: { hiddenModels: [BETA, "offline/archived"] },
			enabledModels: [ALPHA],
		});
		await withRegistry(async (registry, settings) => {
			const bulk = (visible: boolean, snapshot: Settings) =>
				applyDesktopModelVisibility(snapshot, registry, {
					kind: "model-visibility-provider",
					value: "fixture-alpha",
					answers: { value: String(visible) },
				});
			await bulk(false, settings);
			const hidden = await load();
			expect([ALPHA, other, BETA].filter(id => isDesktopModelHidden(hidden, id))).toEqual([ALPHA, other, BETA]);
			await bulk(true, hidden);
			const shown = await load();
			expect([ALPHA, other, BETA, "offline/archived"].filter(id => isDesktopModelHidden(shown, id))).toEqual([
				BETA,
				"offline/archived",
			]);
			expect(cfgEnabledModels.get(shown)).toEqual([ALPHA]);
		});
	});

	it("keeps a declared provider findable before any of its models are available", async () => {
		await withRegistry(async registry => {
			expect(registry.listProviderIds()).toContain("fixture-config-only");
			expect(registry.getAvailable().some(model => model.provider === "fixture-config-only")).toBe(false);
		});
	});
});
