import { getOAuthProviders, providerPauseReason } from "@oh-my-pi/pi-ai/oauth";
import type { OAuthProviderInfo } from "@oh-my-pi/pi-ai/oauth/types";
import { getProviderDefinition } from "@oh-my-pi/pi-ai/registry";
import { authPolicyFor, authProviders } from "@oh-my-pi/pi-catalog/compat/auth";
import { logger } from "@oh-my-pi/pi-utils";
import type { ModelRegistry } from "../../config/model-registry";
import { formatModelStringWithRouting, resolveExactModelIdentity } from "../../config/model-resolver";
import { cfgDisabledProviders, cfgModelRoles } from "../../config/model-settings";
import { operatorValue, type Setting } from "../../config/registry";
import type { SettingProvenance, Settings } from "../../config/settings";
import type {
	AuthStorage,
	CredentialOriginKind,
	OAuthCredential,
	StoredAuthCredential,
} from "../../session/auth-storage";
import type { AgentSession } from "../../session/agent-session";
import { cfgBrowserEnabled } from "../../tools/browser/settings";
import { cfgTitleGenerator, cfgTitleModel } from "../../utils/title-settings";
import { formatProviderName } from "../view-model/chrome/format";
import { cfgSteeringMode } from "../settings";
import type {
	DesktopAction,
	DesktopBrowserPreferences,
	DesktopChoice,
	DesktopPreferences,
	DesktopProvider,
	DesktopProviderAccount,
} from "./binding";
import {
	cfgDesktopColorScheme,
	cfgDesktopDefaultWorktree,
	cfgDesktopFollowUpBehavior,
	cfgDesktopKeepPanelOpen,
	cfgDesktopNotifications,
	cfgDesktopOpenLinks,
	cfgDesktopPinchToZoom,
	cfgDesktopProjectPaths,
	cfgDesktopQuestionSubmit,
	cfgDesktopTabLayout,
	cfgDesktopWrapCode,
	cfgDesktopZoomPercent,
} from "./settings-keys";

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
		titleModelId: cfgTitleModel.get(settings.grantAuthority()),
		defaultModelId: settings.getModelRole("default") ?? "",
		followUpBehavior: cfgDesktopFollowUpBehavior.get(settings),
		keepPanelOpen: cfgDesktopKeepPanelOpen.get(settings),
		zoomPercent: Math.round(cfgDesktopZoomPercent.get(settings)),
		notifications: cfgDesktopNotifications.get(settings),
		defaultWorktree: cfgDesktopDefaultWorktree.get(settings),
		pinchToZoom: cfgDesktopPinchToZoom.get(settings),
		wrapCode: cfgDesktopWrapCode.get(settings),
		questionSubmit: cfgDesktopQuestionSubmit.get(settings),
	};
}

export function shadowedPreference(id: string, source: SettingProvenance): Error {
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

export function readDesktopBrowserPreferences(settings: Settings): DesktopBrowserPreferences {
	return { toolEnabled: cfgBrowserEnabled.get(settings), openLinks: cfgDesktopOpenLinks.get(settings) };
}

export async function applyDesktopBrowserPreference(settings: Settings, action: DesktopAction): Promise<void> {
	await setPreference(
		action.kind === "browser-tool" ? cfgBrowserEnabled : cfgDesktopOpenLinks,
		settings,
		action.value,
	);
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
		case "followUpBehavior":
			return setPreference(cfgDesktopFollowUpBehavior, settings, value);
		case "keepPanelOpen":
			return setPreference(cfgDesktopKeepPanelOpen, settings, value);
		case "zoomPercent":
			return setPreference(cfgDesktopZoomPercent, settings, value);
		case "notifications":
			return setPreference(cfgDesktopNotifications, settings, value);
		case "defaultWorktree":
			return setPreference(cfgDesktopDefaultWorktree, settings, value);
		case "pinchToZoom":
			return setPreference(cfgDesktopPinchToZoom, settings, value);
		case "wrapCode":
			return setPreference(cfgDesktopWrapCode, settings, value);
		case "questionSubmit":
			return setPreference(cfgDesktopQuestionSubmit, settings, value);
		case "steeringMode": {
			await setPreference(cfgSteeringMode, settings, value);
			session.agent.setSteeringMode(cfgSteeringMode.get(settings));
			return;
		}
		case "titleGenerator":
			return setPreference(cfgTitleGenerator, settings, value);
		case "titleModelId": {
			if (value) {
				const model = resolveExactModelIdentity(value, modelRegistry);
				if (!model || !modelRegistry.hasConfiguredAuth(model)) throw new Error(`Model ${value} is not available.`);
				cfgTitleModel.set(settings, value);
			} else {
				cfgTitleModel.unset(settings);
			}
			await settings.flush();
			if (cfgTitleModel.get(settings.grantAuthority()) !== value) {
				throw shadowedPreference("Title model", cfgTitleModel.provenance(settings));
			}
			return;
		}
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

/** The label a provider goes by in OMP, not the raw id when a definition names it. */
export function desktopProviderLabel(id: string): string {
	const name = getProviderDefinition(id)?.name?.trim();
	return name && name.length > 0 ? name : formatProviderName(id);
}

function providerCanSetKey(id: string): boolean {
	const definition = getProviderDefinition(id);
	const policy = authPolicyFor(id);
	const login = policy?.login;
	// An empty-paste/keyless login accepts no stored key, and neither does a
	// transport that resolves its own credentials (Apple, local endpoints).
	const keyless =
		(definition?.allowsMissingApiKey === true && definition.envKeys === undefined) ||
		(definition?.nativeAuthApis?.length ?? 0) > 0 ||
		(login === undefined && policy?.env !== undefined && "hook" in policy.env) ||
		(login?.kind === "api-key" && login.emptyFallback !== undefined);
	if (keyless) return false;
	// OAuth-only logins have no API-key path to store. A paste-a-key OAuth
	// login (OpenRouter), an env/key provider, or a key-returning login does.
	// A provider with a stored OAuth row is not excluded: its API key stays an
	// independent fallback, and removing one never touches the other.
	const oauthOnly =
		login !== undefined &&
		login.kind !== "api-key" &&
		!(login.kind === "oauth-code" && login.pasteKey !== undefined) &&
		policy?.env === undefined &&
		policy?.result !== "api-key";
	return !oauthOnly;
}

/** Sign-in methods indexed by the provider their credentials are stored under (aliases keep their exact ids). */
function signInMethodsByProvider(methods: readonly OAuthProviderInfo[]): Map<string, DesktopChoice[]> {
	const byProvider = new Map<string, DesktopChoice[]>();
	for (const method of methods) {
		if (!method.available) continue;
		const provider = method.storeCredentialsAs ?? method.id;
		const choices = byProvider.get(provider) ?? [];
		choices.push({ id: method.id, label: method.name });
		byProvider.set(provider, choices);
	}
	return byProvider;
}

interface OAuthAccountIdentityFields {
	email?: string;
	accountId?: string;
	projectId?: string;
	enterpriseUrl?: string;
	orgId?: string;
	orgName?: string;
}

function oauthAccountLabel(identity: OAuthAccountIdentityFields, credentialId: number): string {
	const nonEmpty = (value: string | undefined): string | undefined => {
		const trimmed = value?.trim();
		return trimmed && trimmed.length > 0 ? trimmed : undefined;
	};
	const base =
		nonEmpty(identity.email) ??
		nonEmpty(identity.accountId) ??
		nonEmpty(identity.projectId) ??
		nonEmpty(identity.enterpriseUrl) ??
		`OAuth credential #${credentialId}`;
	const org = nonEmpty(identity.orgName) ?? nonEmpty(identity.orgId);
	return org && org !== base ? `${base} (${org})` : base;
}

function oauthAccountDetail(identity: OAuthAccountIdentityFields, credentialId: number): string {
	const label = oauthAccountLabel(identity, credentialId);
	const parts: string[] = [];
	const org = identity.orgName?.trim() || identity.orgId?.trim();
	if (org) parts.push(`org ${org}`);
	for (const value of [identity.email, identity.accountId, identity.projectId, identity.enterpriseUrl]) {
		const trimmed = value?.trim();
		if (trimmed && trimmed !== label && trimmed !== org) parts.push(trimmed);
	}
	parts.push(`oauth #${credentialId}`);
	return parts.join(" · ");
}

const credentialSourceLabels: Record<CredentialOriginKind, string> = {
	runtime: "command line",
	config: "provider configuration",
	oauth: "saved OAuth account",
	api_key: "OMP credential store",
	env: "environment or system credentials",
};

function providerNotice(state: {
	pause?: string;
	enabled: boolean;
	connected: boolean;
	canSetKey: boolean;
	loginCount: number;
	hasCredential: boolean;
	noAuth: boolean;
}): string {
	if (state.pause !== undefined) return state.pause;
	if (!state.enabled) return "";
	if (state.connected) {
		return state.noAuth && !state.hasCredential ? "No authentication required." : "";
	}
	if (state.hasCredential) {
		return "Authentication is configured, but no models are available yet. Refresh models to finish setup.";
	}
	if (state.canSetKey || state.loginCount > 0) return "";
	return state.noAuth ? "No models are available yet." : "No sign-in or API key is available.";
}

/**
 * Providers this workspace can use or add: the registry's bundled, discovered
 * and extension ids; every auth-policy provider (aliases excluded) so a
 * disconnected provider can still receive its first key; stored and disabled
 * ids kept visible so they can be managed again. Connected means the registry
 * currently exposes at least one available model for the provider — a saved
 * key alone is a configuration hint, not proof of a reachable model. The
 * native window only ever sees booleans and account metadata, never credential
 * bytes.
 */
export function readDesktopProviders(
	settings: Settings,
	modelRegistry: ModelRegistry,
	sessionId?: string,
	currentProvider?: string,
): DesktopProvider[] {
	const storage = modelRegistry.authStorage;
	const disabled = new Set(cfgDisabledProviders.get(settings));
	const ids = new Set<string>(modelRegistry.listProviderIds());
	const methodsByProvider = signInMethodsByProvider(getOAuthProviders());
	// Every auth-policy provider (aliases excluded) so a disconnected provider
	// can still receive its first key from Settings.
	for (const policy of authProviders()) {
		if (policy.storeAs === undefined) ids.add(policy.id);
	}
	for (const provider of methodsByProvider.keys()) ids.add(provider);
	for (const row of storage.credentials.list()) ids.add(row.provider);
	for (const id of disabled) ids.add(id);
	// One catalog composition per read: connected must reflect an actually
	// available model (including configured `auth: none` and keyless local
	// endpoints), not just a stored credential.
	const availableProviders = new Set(modelRegistry.getAvailable().map(model => model.provider));

	const providers: DesktopProvider[] = [];
	for (const id of ids) {
		const enabled = !disabled.has(id);
		const rows = storage.credentials.list(id);
		const hasStoredKey = rows.some(row => row.credential.type === "api_key");
		const hasOAuth = rows.some(row => row.credential.type === "oauth");
		const pause = providerPauseReason(id);
		const loginMethods = pause === undefined ? (methodsByProvider.get(id) ?? []) : [];
		const definition = getProviderDefinition(id);
		const noAuth = definition?.allowsMissingApiKey === true;
		const source = storage.keys.source(id);
		const keyless = storage.keys.keyless(id);
		const hasCredential = source !== undefined || hasStoredKey || hasOAuth || keyless;
		const connected = pause === undefined && availableProviders.has(id);
		const canSetKey = pause === undefined && providerCanSetKey(id);
		const accounts = hasOAuth
			? providerAccounts(storage, id, sessionId, connected, id === currentProvider, source?.kind)
			: [];
		providers.push({
			id,
			label: desktopProviderLabel(id),
			connected,
			enabled,
			canSetKey,
			hasStoredKey,
			source: source ? credentialSourceLabels[source.kind] : "",
			notice: providerNotice({
				pause,
				enabled,
				connected,
				canSetKey,
				loginCount: loginMethods.length,
				hasCredential,
				noAuth,
			}),
			loginMethods,
			accounts,
		});
	}
	providers.sort(
		(left, right) =>
			Number(right.enabled) - Number(left.enabled) ||
			Number(right.connected) - Number(left.connected) ||
			left.label.localeCompare(right.label) ||
			left.id.localeCompare(right.id),
	);
	return providers;
}

function providerAccounts(
	storage: AuthStorage,
	provider: string,
	sessionId: string | undefined,
	connected: boolean,
	isCurrentProvider: boolean,
	sourceKind: CredentialOriginKind | undefined,
): DesktopProviderAccount[] {
	const canUse = connected && isCurrentProvider && sourceKind !== "runtime" && sourceKind !== "config";
	// `oauth.accounts` hides every row while an explicit key suppresses OAuth.
	// Stored accounts stay listed so they can still be inspected or removed.
	const summaries = storage.oauth.accounts(provider, sessionId);
	if (summaries.length > 0) {
		return summaries.map(account => ({
			id: String(account.credentialId),
			label: oauthAccountLabel(account, account.credentialId),
			detail: oauthAccountDetail(account, account.credentialId),
			active: account.active,
			canUse,
		}));
	}
	return storage.credentials
		.list(provider)
		.filter((row): row is StoredAuthCredential & { credential: OAuthCredential } => row.credential.type === "oauth")
		.map(row => ({
			id: String(row.id),
			label: oauthAccountLabel(row.credential, row.id),
			detail: oauthAccountDetail(row.credential, row.id),
			active: false,
			canUse: false,
		}));
}

/** Load the provider's models again after a credential or switch change; a network failure must not undo the saved choice. */
async function refreshProviderModels(modelRegistry: ModelRegistry, provider: string): Promise<void> {
	try {
		await modelRegistry.refreshProvider(provider, "offline");
	} catch (error) {
		logger.warn("Desktop could not refresh a provider's models", {
			provider,
			error: error instanceof Error ? error.name : "unknown",
		});
	}
}

function providerFromAction(
	action: DesktopAction,
	session: AgentSession,
	modelRegistry: ModelRegistry,
): DesktopProvider {
	const provider = readDesktopProviders(
		session.settings,
		modelRegistry,
		session.sessionId,
		session.model?.provider,
	).find(candidate => candidate.id === action.value);
	if (!provider) throw new Error("That provider is not available in this workspace.");
	return provider;
}

/**
 * Applies one Providers-page gesture. Resolves with the confirmation the host
 * shows through `setSettingsStatus`; errors are safe to show too and never
 * contain the submitted key.
 */
export async function applyDesktopProviderAction(
	action: DesktopAction,
	session: AgentSession,
	modelRegistry: ModelRegistry,
): Promise<string> {
	const provider = providerFromAction(action, session, modelRegistry);
	switch (action.kind) {
		case "provider-key": {
			if (!provider.canSetKey) throw new Error(`${provider.label} does not accept an API key here.`);
			const value = action.answers.value;
			const key = typeof value === "string" ? value.trim() : "";
			if (key.length === 0) throw new Error("Enter an API key.");
			if (key.length > 16_384) throw new Error("The API key is too long.");
			if (/\s/.test(key)) throw new Error("The API key contains whitespace.");
			try {
				// Upsert keeps an existing OAuth login; an alias replace would delete it.
				await modelRegistry.authStorage.credentials.upsert(provider.id, {
					type: "api_key",
					key,
					source: "login",
				});
			} catch {
				// The storage error can echo input; never surface or log the key.
				throw new Error(`Could not save the API key for ${provider.label}.`);
			}
			const stored = modelRegistry.authStorage.credentials
				.list(provider.id)
				.some(row => row.credential.type === "api_key");
			if (!stored) throw new Error(`The API key for ${provider.label} was not saved.`);
			// The first key is also the first chance to discover the provider's
			// models and adopt a default when this session has none. A discovery
			// failure must not undo the saved key.
			try {
				await session.refreshAfterLogin(provider.id);
				return `Saved an API key for ${provider.label}.`;
			} catch {
				return `Saved an API key for ${provider.label}. New models could not be loaded yet.`;
			}
		}
		case "provider-remove-key": {
			const rows = modelRegistry.authStorage.credentials
				.list(provider.id)
				.filter(row => row.credential.type === "api_key");
			if (rows.length === 0) throw new Error(`There is no stored API key for ${provider.label}.`);
			for (const row of rows) {
				const removed = await modelRegistry.authStorage.credentials.removeById(provider.id, row.id);
				if (!removed) throw new Error(`Could not remove the stored API key for ${provider.label}.`);
			}
			const remaining = modelRegistry.authStorage.credentials
				.list(provider.id)
				.some(row => row.credential.type === "api_key");
			if (remaining) throw new Error(`The stored API key for ${provider.label} is still present.`);
			await refreshProviderModels(modelRegistry, provider.id);
			return `Removed the stored API key for ${provider.label}.`;
		}
		case "provider-enabled": {
			const desired = action.answers.value;
			if (desired !== "true" && desired !== "false") {
				throw new Error("Choose whether the provider is enabled.");
			}
			const enabled = desired === "true";
			const settings = session.settings;
			const previous = cfgDisabledProviders.get(settings);
			const next = enabled
				? previous.filter(id => id !== provider.id)
				: previous.includes(provider.id)
					? previous
					: [...previous, provider.id];
			const changed = next.length !== previous.length || next.some((id, index) => id !== previous[index]);
			if (!changed) return `${provider.label} is already ${enabled ? "enabled" : "disabled"}.`;
			cfgDisabledProviders.set(settings, next);
			await settings.flush();
			const readback = cfgDisabledProviders.get(settings);
			if (readback.includes(provider.id) === enabled) {
				throw shadowedPreference(cfgDisabledProviders.id, cfgDisabledProviders.provenance(settings));
			}
			await refreshProviderModels(modelRegistry, provider.id);
			if (enabled && !provider.connected && provider.notice) {
				return `Enabled ${provider.label}. ${provider.notice}`;
			}
			return `${enabled ? "Enabled" : "Disabled"} ${provider.label}.`;
		}
		case "provider-use-account": {
			const accountId = action.answers.accountId;
			if (!accountId) throw new Error("Choose a stored account.");
			if (session.isStreaming) {
				throw new Error("Wait for the current turn to finish before changing accounts.");
			}
			if (session.model?.provider !== provider.id) {
				throw new Error(`Switch to a model from ${provider.label} before choosing its account.`);
			}
			const authStorage = modelRegistry.authStorage;
			const workspaceSessionId = session.sessionManager.getSessionId();
			await authStorage.credentials.reload();
			// A workspace switch during the reload must not pin an account into the
			// new session under the previous model's provider.
			if (session.sessionManager.getSessionId() !== workspaceSessionId || session.model?.provider !== provider.id) {
				throw new Error("The active session changed.");
			}
			const row = authStorage.credentials
				.list(provider.id)
				.find(candidate => candidate.credential.type === "oauth" && String(candidate.id) === accountId);
			if (!row || row.credential.type !== "oauth") {
				throw new Error(`That account is no longer stored for ${provider.label}.`);
			}
			if (!session.pinCurrentProviderOAuthAccount(row.id)) {
				throw new Error(`Could not use that ${provider.label} account.`);
			}
			const label = oauthAccountLabel(row.credential, row.id);
			return `Using ${label} for ${provider.label}.`;
		}
		case "provider-remove-account": {
			const accountId = action.answers.accountId;
			if (!accountId) throw new Error("Choose a stored account.");
			if (session.isStreaming) {
				throw new Error("Wait for the current turn to finish before changing accounts.");
			}
			const authStorage = modelRegistry.authStorage;
			const workspaceSessionId = session.sessionManager.getSessionId();
			// Provider affinity keys off the agent session id, not the workspace
			// file: pin/active lookups and release must use that same id.
			const affinitySessionId = session.sessionId;
			await authStorage.credentials.reload();
			const row = authStorage.credentials
				.list(provider.id)
				.find(candidate => candidate.credential.type === "oauth" && String(candidate.id) === accountId);
			if (!row || row.credential.type !== "oauth") {
				throw new Error(`That account is no longer stored for ${provider.label}.`);
			}
			if (session.sessionManager.getSessionId() !== workspaceSessionId) {
				throw new Error("The active session changed.");
			}
			const label = oauthAccountLabel(row.credential, row.id);
			// Release an active pin first so the removed row's slot cannot hand
			// this session to a different account on the next resolve. The
			// provider-wide store is never touched, so a sibling account or API
			// key stays exactly as it was.
			const active = authStorage.oauth
				.accounts(provider.id, affinitySessionId)
				.some(account => account.credentialId === row.id && account.active);
			if (active) authStorage.sessions.release(provider.id, affinitySessionId);
			const removed = await authStorage.credentials.removeById(provider.id, row.id);
			if (!removed) throw new Error(`Could not remove that ${provider.label} account.`);
			await refreshProviderModels(modelRegistry, provider.id);
			return `Removed ${label} from ${provider.label}.`;
		}
		default:
			throw new Error(`Unknown provider action: ${action.kind}`);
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
