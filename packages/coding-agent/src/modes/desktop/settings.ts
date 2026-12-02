import type { ModelRegistry } from "../../config/model-registry";
import { formatModelStringWithRouting, resolveExactModelIdentity } from "../../config/model-resolver";
import { cfgModelRoles } from "../../config/model-settings";
import { operatorValue, type Setting } from "../../config/registry";
import type { SettingProvenance, Settings } from "../../config/settings";
import type { AgentSession } from "../../session/agent-session";
import { cfgTitleGenerator } from "../../utils/title-settings";
import { cfgSteeringMode } from "../settings";
import type { DesktopPreferences } from "./binding";
import { cfgDesktopColorScheme, cfgDesktopProjectPaths, cfgDesktopTabLayout } from "./settings-keys";

const desktopProjectPaths = operatorValue(cfgDesktopProjectPaths).map(paths => {
	const unique = new Set<string>();
	for (const path of paths) if (typeof path === "string" && path.length > 0) unique.add(path);
	return unique.size === paths.length ? paths : [...unique];
});

export function readDesktopPreferences(settings: Settings): DesktopPreferences {
	return {
		colorScheme: cfgDesktopColorScheme.get(settings),
		tabLayout: cfgDesktopTabLayout.get(settings),
		steeringMode: cfgSteeringMode.get(settings),
		titleGenerator: cfgTitleGenerator.get(settings),
		defaultModelId: settings.getModelRole("default") ?? "",
	};
}

function shadowedPreference(id: string, source: SettingProvenance): Error {
	const layer = {
		env: "an environment variable",
		runtime: "a runtime override",
		overlay: "a config overlay",
		project: "the project config",
		global: "the current settings",
		default: "the current settings",
	}[source];
	return new Error(`Saved to your profile, but ${id} is still set by ${layer}.`);
}

async function setPreference<T>(setting: Setting<T>, settings: Settings, value: string): Promise<void> {
	const selected = setting.parse(value);
	setting.set(settings, selected);
	await settings.flush();
	if (setting.get(settings) !== selected) throw shadowedPreference(setting.id, setting.provenance(settings));
}

export async function applyDesktopPreference(
	settings: Settings,
	session: AgentSession,
	modelRegistry: ModelRegistry,
	key: string,
	value: string,
): Promise<void> {
	const steeringModeBefore = cfgSteeringMode.get(settings);
	switch (key) {
		case "colorScheme":
			return setPreference(cfgDesktopColorScheme, settings, value);
		case "tabLayout":
			return setPreference(cfgDesktopTabLayout, settings, value);
		case "steeringMode": {
			await setPreference(cfgSteeringMode, settings, value);
			session.agent.setSteeringMode(cfgSteeringMode.get(settings));
			return;
		}
		case "titleGenerator":
			return setPreference(cfgTitleGenerator, settings, value);
		case "defaultModelId": {
			if (!value) throw new Error("Choose an available model.");
			const model = resolveExactModelIdentity(value, modelRegistry);
			if (!model || !modelRegistry.hasConfiguredAuth(model)) {
				throw new Error(`Model ${value} is not available.`);
			}
			if (settings.getModelRoleProvenance("default") === "runtime") {
				// setModelRole also rewrites an existing runtime role, including a --model pin.
				cfgModelRoles.setEntry(settings, "default", value);
			} else {
				settings.setModelRole("default", value);
			}
			await settings.flush();
			if (settings.getModelRole("default") !== value) {
				throw shadowedPreference("Default model", settings.getModelRoleProvenance("default"));
			}
			if (!session.model || formatModelStringWithRouting(session.model) !== value) {
				await session.setModel(model);
			}
			session.agent.setSteeringMode(steeringModeBefore);
			return;
		}
		default:
			throw new Error(`Unknown desktop preference: ${key}`);
	}
}

export function readDesktopProjectPaths(settings: Settings): readonly string[] {
	return desktopProjectPaths.get(settings);
}

export async function rememberDesktopProject(settings: Settings, path: string): Promise<void> {
	cfgDesktopProjectPaths.setMember(settings, path, { member: true });
	await settings.flush();
	if (!readDesktopProjectPaths(settings).includes(path)) {
		throw shadowedPreference(cfgDesktopProjectPaths.id, cfgDesktopProjectPaths.provenance(settings));
	}
}
