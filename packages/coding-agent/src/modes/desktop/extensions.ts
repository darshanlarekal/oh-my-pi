/**
 * Desktop Extensions popover data.
 *
 * The native menu only renders rows and gestures; discovery, MCP persistence
 * and live runtime changes stay in the worker that owns the session. Opening
 * the menu never connects or disconnects a server: a toggle is the only action
 * that reaches the live MCP manager.
 */
import type { ExtensionDashboardRuntime } from "../../extensibility/inventory/extension-dashboard";
import { sanitizeDisplayLine } from "../../extensibility/inventory/display-text";
import {
	type MCPConnectionHealth,
	type MCPRuntimeSource,
	snapshotMcpRuntime,
} from "../../extensibility/inventory/mcp-runtime";
import { type Extension, isShadowedExtension } from "../../extensibility/inventory/types";
import type { AgentSession } from "../../session/agent-session";
import { getMCPConfigPath, logger } from "@oh-my-pi/pi-utils";
import { MCPManager } from "../../mcp/manager";
import { createExtensionDashboardRuntime } from "../components/extensions/dashboard-runtime";
import type { DesktopAction, DesktopExtensionItem, DesktopExtensions } from "./binding";

const TOGGLE_ACTION = "extensions-toggle";

const HEALTH_LABEL: Record<MCPConnectionHealth, string> = {
	connected: "Connected",
	connecting: "Connecting",
	disconnected: "Not connected",
	inactive: "Off",
};

/** Serializes toggles for one session so two quick presses cannot interleave reads. */
const actionQueues = new WeakMap<AgentSession, Promise<unknown>>();

function serialize<T>(session: AgentSession, task: () => Promise<T>): Promise<T> {
	const previous = actionQueues.get(session) ?? Promise.resolve();
	const next = previous.then(task, task);
	actionQueues.set(
		session,
		next.then(
			() => {},
			() => {},
		),
	);
	return next;
}

function runtimeFor(session: AgentSession): ExtensionDashboardRuntime {
	const manager = MCPManager.instance();
	return createExtensionDashboardRuntime({
		cwd: session.sessionManager.getCwd(),
		settings: session.settings,
		extensionRoots: () => session.effectiveExtensionRoots,
		mcpManager: manager instanceof MCPManager ? manager : undefined,
		onMcpToolsChanged: tools => session.refreshMCPTools(tools),
		browserMcpFilterEnabled: () => session.getEvalPreludes().some(definition => definition.name === "browser"),
	});
}

function sourceLabel(extension: Extension): string {
	const level =
		extension.source.level === "project" ? "project" : extension.source.level === "user" ? "user" : "built-in";
	const provider = sanitizeDisplayLine(extension.source.providerName || extension.source.provider);
	return `${provider} · ${level}`;
}

function mcpItem(extension: Extension, source: MCPRuntimeSource | undefined): DesktopExtensionItem {
	const shadowed = isShadowedExtension(extension);
	const providerDisabled = extension.disabledReason === "provider-disabled";
	const enabled = extension.state === "active";
	const snapshot = shadowed
		? undefined
		: snapshotMcpRuntime(extension.raw as Parameters<typeof snapshotMcpRuntime>[0], source, {
				enabled,
				shadowed,
			});
	const health = snapshot?.health ?? (enabled ? "disconnected" : "inactive");
	const count = snapshot?.tools.length ?? 0;
	const tools = count > 0 ? ` · ${count} tool${count === 1 ? "" : "s"}` : "";
	const detail = shadowed
		? `Shadowed by ${sanitizeDisplayLine(extension.shadowedBy ?? "a higher-precedence source")}`
		: providerDisabled
			? `Provider off · ${sourceLabel(extension)}`
			: `${HEALTH_LABEL[health]}${tools} · ${sourceLabel(extension)}`;
	let state: string;
	if (shadowed) state = "shadowed";
	else if (providerDisabled) state = "provider-disabled";
	else if (enabled) state = health;
	else state = "disabled";
	return {
		id: extension.id,
		label: sanitizeDisplayLine(extension.name),
		kind: "mcp",
		detail,
		path: extension.path,
		state,
		enabled,
		toggleable: !shadowed && !providerDisabled,
	};
}

function pluginItem(extension: Extension): DesktopExtensionItem {
	const shadowed = isShadowedExtension(extension);
	const providerDisabled = extension.disabledReason === "provider-disabled";
	const enabled = !shadowed && !providerDisabled && extension.state === "active";
	return {
		id: extension.id,
		label: sanitizeDisplayLine(extension.displayName || extension.name),
		kind: "plugin",
		detail: sourceLabel(extension),
		path: extension.path,
		state: shadowed ? "shadowed" : providerDisabled ? "provider-disabled" : extension.state,
		enabled,
		toggleable: !shadowed && !providerDisabled,
	};
}

function skillItem(extension: Extension): DesktopExtensionItem {
	const description = extension.description?.trim();
	const shadowed = isShadowedExtension(extension);
	const providerDisabled = extension.disabledReason === "provider-disabled";
	const detail = description
		? `${sanitizeDisplayLine(description)} · ${sourceLabel(extension)}`
		: sourceLabel(extension);
	return {
		id: extension.id,
		label: sanitizeDisplayLine(extension.name),
		kind: "skill",
		detail,
		path: extension.path,
		state: shadowed ? "shadowed" : providerDisabled ? "provider-disabled" : extension.state,
		enabled: !shadowed && !providerDisabled && extension.state === "active",
		toggleable: !shadowed && !providerDisabled,
	};
}

/** Turn the full capability inventory into the three groups the desktop menu shows. */
export function desktopExtensionRows(
	extensions: readonly Extension[],
	source: MCPRuntimeSource | undefined,
): DesktopExtensionItem[] {
	const rows: DesktopExtensionItem[] = [];
	for (const extension of extensions) {
		if (extension.kind === "mcp") rows.push(mcpItem(extension, source));
		else if (extension.kind === "extension-module" && extension.source.provider !== "native")
			rows.push(pluginItem(extension));
		else if (extension.kind === "skill") rows.push(skillItem(extension));
	}
	return rows.sort(
		(a, b) => a.kind.localeCompare(b.kind) || a.label.localeCompare(b.label, undefined, { sensitivity: "base" }),
	);
}

function failure(requestId: string, message: string, configPath = ""): DesktopExtensions {
	return { requestId, rows: [], configPath, error: message };
}

/** Read one complete Extensions snapshot for an `extensions-list` gesture. */
export async function readDesktopExtensions(session: AgentSession, action: DesktopAction): Promise<DesktopExtensions> {
	const requestId = action.answers.requestId ?? "";
	const cwd = session.sessionManager.getCwd();
	const configPath = getMCPConfigPath("user", cwd);
	if (session.isDisposed) return failure(requestId, "The workspace is closed.", configPath);
	const runtime = runtimeFor(session);
	try {
		const extensions = await runtime.loadExtensions(runtime.getDisabledExtensions());
		return {
			requestId,
			rows: desktopExtensionRows(extensions, runtime.mcpSource),
			configPath,
			error: "",
		};
	} catch (error) {
		logger.warn("Desktop could not read extensions", { error: String(error) });
		return failure(requestId, "The extension inventory could not be read.", configPath);
	}
}

async function reload(runtime: ExtensionDashboardRuntime, requestId: string, cwd: string): Promise<DesktopExtensions> {
	const extensions = await runtime.loadExtensions(runtime.getDisabledExtensions());
	return {
		requestId,
		rows: desktopExtensionRows(extensions, runtime.mcpSource),
		configPath: getMCPConfigPath("user", cwd),
		error: "",
	};
}

/**
 * Pure update for the `disabledExtensions` setting: enabling removes the id,
 * disabling appends it once. The input array is never mutated.
 */
export function nextDisabledExtensionIds(disabled: readonly string[], id: string, enabled: boolean): string[] {
	const next = disabled.slice();
	const at = next.indexOf(id);
	if (enabled) {
		if (at !== -1) next.splice(at, 1);
	} else if (at === -1) {
		next.push(id);
	}
	return next;
}

/** Toggle a discovered plugin or skill through the DASH `disabledExtensions` setting. */
async function toggleInstalledExtension(
	session: AgentSession,
	runtime: ExtensionDashboardRuntime,
	extensions: readonly Extension[],
	requestId: string,
	cwd: string,
	configPath: string,
	kind: "plugin" | "skill",
	id: string,
	enabled: boolean,
): Promise<DesktopExtensions> {
	const owner = extensions.find(extension => extension.id === id);
	if (!owner) {
		return failure(requestId, `The extension “${sanitizeDisplayLine(id)}” is no longer installed.`, configPath);
	}
	const supported =
		kind === "skill"
			? owner.kind === "skill"
			: owner.kind === "extension-module" && owner.source.provider !== "native";
	if (!supported) {
		return failure(requestId, "That extension cannot be toggled here.", configPath);
	}
	if (isShadowedExtension(owner)) {
		return failure(
			requestId,
			`“${sanitizeDisplayLine(owner.displayName || owner.name)}” is shadowed by ${sanitizeDisplayLine(owner.shadowedBy ?? "a higher-precedence source")}.`,
			configPath,
		);
	}
	if (owner.disabledReason === "provider-disabled") {
		return failure(requestId, "That extension’s provider is switched off.", configPath);
	}
	const before = runtime.getDisabledExtensions();
	const next = nextDisabledExtensionIds(before, owner.id, enabled);
	const changed = next.length !== before.length || next.some((value, index) => value !== before[index]);
	let applyError = "";
	if (changed) {
		runtime.setDisabledExtensions(next);
		try {
			await session.settings.flush();
		} catch (error) {
			logger.warn("Desktop could not save extension toggle", { id: owner.id, enabled, error: String(error) });
			applyError = "The extension change is active for this session, but it could not be saved.";
		}
	}
	try {
		const refreshed = await reload(runtime, requestId, cwd);
		return applyError ? { ...refreshed, error: applyError } : refreshed;
	} catch (error) {
		logger.warn("Desktop could not refresh extensions after toggle", { error: String(error) });
		return failure(requestId, applyError || "The extension inventory could not be refreshed.", configPath);
	}
}

/**
 * Apply one `extensions-toggle` gesture, then answer with the refreshed
 * inventory. MCP rows are switched in mcp.json and the live manager; plugin
 * and skill rows use the same `disabledExtensions` setting as the DASH
 * dashboard. Only rows the inventory marks toggleable send this action.
 */
export async function applyDesktopExtensionAction(
	session: AgentSession,
	action: DesktopAction,
): Promise<DesktopExtensions> {
	const requestId = action.answers.requestId ?? "";
	const cwd = session.sessionManager.getCwd();
	const configPath = getMCPConfigPath("user", cwd);
	if (action.kind !== TOGGLE_ACTION) {
		return failure(requestId, "Unknown extension action.", configPath);
	}
	const id = action.value;
	const kind = action.answers.kind;
	const enabled = action.answers.value === "true";
	const itemKind = kind === "plugin" || kind === "skill" ? kind : undefined;
	if (kind !== undefined && kind !== "mcp" && itemKind === undefined) {
		return failure(requestId, "Unknown extension kind.", configPath);
	}
	if (!id) {
		return failure(requestId, itemKind ? "No extension was selected." : "No MCP server was selected.", configPath);
	}
	if (session.isDisposed) return failure(requestId, "The workspace is closed.", configPath);

	return serialize(session, async () => {
		const runtime = runtimeFor(session);
		try {
			const before = await runtime.loadExtensions(runtime.getDisabledExtensions());
			if (itemKind) {
				return toggleInstalledExtension(
					session,
					runtime,
					before,
					requestId,
					cwd,
					configPath,
					itemKind,
					id,
					enabled,
				);
			}
			const name = id;
			const owner = before.find(
				extension => extension.kind === "mcp" && extension.name === name && !isShadowedExtension(extension),
			);
			if (!owner) {
				return {
					...failure(requestId, `MCP server “${sanitizeDisplayLine(name)}” is no longer configured.`, configPath),
				};
			}
			if (owner.disabledReason === "provider-disabled") {
				return failure(requestId, "That MCP provider is switched off.", configPath);
			}
			const writable =
				owner.source.provider === "native" || owner.source.provider === "mcp-json" ? owner.path : undefined;
			try {
				await runtime.persistMcpToggle(name, enabled, writable);
			} catch (error) {
				logger.warn("Desktop could not persist MCP toggle", { name, enabled, error: String(error) });
				return failure(requestId, `Could not save the MCP server “${name}”.`, configPath);
			}
			let applyError = "";
			try {
				await runtime.applyMcpToggle(name, enabled);
			} catch (error) {
				logger.warn("Desktop could not apply MCP toggle", { name, enabled, error: String(error) });
				applyError = `Saved, but the live MCP server “${name}” did not update.`;
			}
			if (enabled) {
				const disabled = runtime.getDisabledExtensions();
				const legacyId = `mcp:${name}`;
				if (disabled.includes(legacyId)) {
					runtime.setDisabledExtensions(disabled.filter(candidate => candidate !== legacyId));
				}
			}
			try {
				const next = await reload(runtime, requestId, cwd);
				return applyError ? { ...next, error: applyError } : next;
			} catch (error) {
				logger.warn("Desktop could not refresh extensions after toggle", { error: String(error) });
				return failure(requestId, applyError || "The extension inventory could not be refreshed.", configPath);
			}
		} catch (error) {
			logger.warn("Desktop could not toggle extension", { id, enabled, error: String(error) });
			return failure(requestId, `Could not update “${sanitizeDisplayLine(id)}”.`, configPath);
		}
	});
}

/**
 * Follow live MCP status while the menu is open. Plugin and skill discovery is
 * read from disk on each open/refresh; only MCP state changes get a push.
 * The returned unsubscribe also stops the runtime's listener set.
 */
export function watchDesktopExtensions(session: AgentSession, onChange: () => void): () => void {
	if (session.isDisposed) return () => {};
	const unsubscribers = runtimeFor(session).subscribeMcpChanges(() => {
		if (!session.isDisposed) onChange();
	});
	return () => {
		for (const unsubscribe of unsubscribers) unsubscribe();
	};
}
