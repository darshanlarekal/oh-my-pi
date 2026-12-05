import { getFactoryDroidCreditRate, getModelPricingStatus } from "@oh-my-pi/pi-catalog/models";
import type { ModelRegistry } from "../../config/model-registry";
import type { Settings } from "../../config/settings";
import { formatModelStringWithRouting } from "../../config/model-resolver";
import type { DesktopAction, DesktopModel } from "./binding";
import { desktopProviderLabel, shadowedPreference } from "./settings";
import { cfgDesktopFavoriteModels, cfgDesktopHiddenModels } from "./settings-keys";

export function isDesktopModelHidden(settings: Settings, id: string): boolean {
	return cfgDesktopHiddenModels.get(settings.grantAuthority()).includes(id);
}

/** Keep even hidden models on the settings page so they can be shown again. */
export function readDesktopModels(settings: Settings, registry: ModelRegistry): DesktopModel[] {
	const authority = settings.grantAuthority();
	const hidden = new Set(cfgDesktopHiddenModels.get(authority));
	const favorites = new Set(cfgDesktopFavoriteModels.get(authority));
	const usageOrder = settings.getStorage()?.getModelUsageOrder();
	const labels = new Map<string, string>();
	const models: DesktopModel[] = registry.getAvailable().map(model => {
		const id = formatModelStringWithRouting(model);
		let provider = labels.get(model.provider);
		if (provider === undefined) {
			provider = desktopProviderLabel(model.provider);
			labels.set(model.provider, provider);
		}
		return {
			id,
			label: model.name || model.id,
			provider,
			providerId: model.provider,
			hidden: hidden.has(id),
			favorite: favorites.has(id),
			free: getModelPricingStatus(model) === "free" && (getFactoryDroidCreditRate(model)?.rate ?? 0) === 0,
		};
	});
	if (usageOrder?.length) {
		const eligible = new Map<string, DesktopModel>();
		for (const model of models) {
			if (!model.hidden && !model.favorite) eligible.set(model.id, model);
		}
		let rank = 0;
		for (const id of usageOrder) {
			const model = eligible.get(id);
			if (!model) continue;
			model.recentRank = rank++;
			if (rank === 8) break;
		}
	}
	return models.sort(
		(left, right) =>
			left.provider.localeCompare(right.provider) ||
			left.providerId.localeCompare(right.providerId) ||
			left.label.localeCompare(right.label) ||
			left.id.localeCompare(right.id),
	);
}

export async function applyDesktopModelFavorite(
	settings: Settings,
	registry: ModelRegistry,
	action: DesktopAction,
): Promise<void> {
	const value = action.answers.value;
	if (value !== "true" && value !== "false") throw new Error("Choose whether to favorite the model.");
	const favorite = value === "true";
	if (favorite && !registry.getAvailable().some(model => formatModelStringWithRouting(model) === action.value)) {
		throw new Error("That model is no longer available. Refresh the model list.");
	}
	cfgDesktopFavoriteModels.setMember(settings, action.value, { member: favorite });
	await settings.flush();
	if (cfgDesktopFavoriteModels.get(settings.grantAuthority()).includes(action.value) !== favorite) {
		throw shadowedPreference("Favorite models", cfgDesktopFavoriteModels.provenance(settings));
	}
}

export async function applyDesktopModelVisibility(
	settings: Settings,
	registry: ModelRegistry,
	action: DesktopAction,
): Promise<string> {
	if (action.kind === "model-visibility-reset") {
		cfgDesktopHiddenModels.unset(settings);
		await settings.flush();
		if (cfgDesktopHiddenModels.get(settings.grantAuthority()).length > 0) {
			throw shadowedPreference("Model picker visibility", cfgDesktopHiddenModels.provenance(settings));
		}
		return "All available models are shown in the picker.";
	}

	const value = action.answers.value;
	if (value !== "true" && value !== "false") throw new Error("Choose whether to show models in the picker.");
	const hidden = value === "false";
	if (action.kind === "model-visibility-provider") {
		const ids = registry
			.getAvailable()
			.filter(model => model.provider === action.value)
			.map(model => formatModelStringWithRouting(model));
		if (ids.length === 0) throw new Error("That provider no longer has available models. Refresh the model list.");
		cfgDesktopHiddenModels.setMember(settings, ids, { member: hidden });
		await settings.flush();
		const hiddenIds = new Set(cfgDesktopHiddenModels.get(settings.grantAuthority()));
		if (ids.some(id => hiddenIds.has(id) !== hidden)) {
			throw shadowedPreference("Model picker visibility", cfgDesktopHiddenModels.provenance(settings));
		}
		const provider = desktopProviderLabel(action.value);
		return `${hidden ? "Hidden from" : "Shown in"} the picker: all ${provider} models.`;
	}
	const model = registry.getAvailable().find(candidate => formatModelStringWithRouting(candidate) === action.value);
	if (!model) throw new Error("That model is no longer available. Refresh the model list.");
	cfgDesktopHiddenModels.setMember(settings, action.value, { member: hidden });
	await settings.flush();
	if (isDesktopModelHidden(settings, action.value) !== hidden) {
		throw shadowedPreference("Model picker visibility", cfgDesktopHiddenModels.provenance(settings));
	}
	return `${hidden ? "Hidden from the picker" : "Shown in the picker"}: ${model.name || model.id}.`;
}
