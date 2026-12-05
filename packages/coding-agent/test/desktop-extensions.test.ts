import { describe, expect, it } from "bun:test";
import type { MCPRuntimeSource } from "@oh-my-pi/pi-coding-agent/extensibility/inventory/mcp-runtime";
import type { Extension } from "@oh-my-pi/pi-coding-agent/extensibility/inventory/types";
import type { AgentSession } from "@oh-my-pi/pi-coding-agent/session/agent-session";
import type { DesktopAction } from "../src/modes/desktop/binding";
import {
	applyDesktopExtensionAction,
	desktopExtensionRows,
	nextDisabledExtensionIds,
	readDesktopExtensions,
} from "../src/modes/desktop/extensions";

function extension(overrides: Partial<Extension> & Pick<Extension, "kind" | "name">): Extension {
	const name = overrides.name;
	return {
		id: `${overrides.kind}:${name}`,
		displayName: name,
		description: undefined,
		trigger: undefined,
		path: `/tmp/${name}`,
		source: { provider: "native", providerName: "OMP", level: "user" },
		state: "active",
		raw: {},
		...overrides,
	};
}

const mcpSource: MCPRuntimeSource = {
	getConnectionStatus: () => "connected",
	getConnection: name => ({
		name,
		config: { command: "secret-command", env: { API_TOKEN: "never-show" } },
		serverInfo: { name: "Alpha server" },
		tools: [{ name: "one" }, { name: "two" }],
	}),
	getTools: () => [],
};

describe("Desktop Extensions rows", () => {
	it("groups only MCP, installed plugins and skills, with truthful counts and live MCP state", () => {
		const rows = desktopExtensionRows(
			[
				extension({
					kind: "mcp",
					name: "alpha",
					path: "/tmp/mcp.json",
					raw: { name: "alpha", command: "secret-command", env: { API_TOKEN: "never-show" } },
				}),
				extension({
					kind: "mcp",
					name: "paused",
					state: "disabled",
					disabledReason: "item-disabled",
					raw: { name: "paused", enabled: false },
				}),
				extension({
					kind: "extension-module",
					name: "repo-tools",
					displayName: "Repo tools",
					source: { provider: "omp-plugins", providerName: "Agent Plugins", level: "project" },
					path: "/tmp/plugin/index.ts",
				}),
				extension({
					kind: "extension-module",
					name: "core-hook",
					source: { provider: "native", providerName: "OMP", level: "native" },
				}),
				extension({ kind: "skill", name: "humanizer", description: "De-AI prose" }),
				extension({ kind: "rule", name: "style", path: "/tmp/rule.md" }),
			],
			mcpSource,
		);
		expect(rows.map(row => [row.kind, row.label])).toEqual([
			["mcp", "alpha"],
			["mcp", "paused"],
			["plugin", "Repo tools"],
			["skill", "humanizer"],
		]);
		const alpha = rows[0];
		expect(alpha).toMatchObject({
			kind: "mcp",
			state: "connected",
			enabled: true,
			toggleable: true,
			detail: "Connected · 2 tools · OMP · user",
		});
		expect(rows[1]).toMatchObject({ state: "disabled", enabled: false, toggleable: true });
		expect(rows[2]).toMatchObject({
			toggleable: true,
			enabled: true,
			detail: "Agent Plugins · project",
		});
		expect(rows[3]).toMatchObject({
			toggleable: true,
			enabled: true,
			detail: "De-AI prose · OMP · user",
		});
		const serialized = JSON.stringify(rows);
		expect(serialized).not.toContain("secret-command");
		expect(serialized).not.toContain("never-show");
		expect(serialized).not.toContain("core-hook");
		expect(serialized).not.toContain("style");
	});

	it("marks shadowed and provider-off servers non-toggleable instead of faking a switch", () => {
		const rows = desktopExtensionRows(
			[
				extension({
					kind: "mcp",
					name: "winner",
					shadowedBy: "native config",
					raw: { name: "winner" },
				}),
				extension({
					kind: "mcp",
					name: "provider-off",
					state: "disabled",
					disabledReason: "provider-disabled",
					raw: { name: "provider-off" },
				}),
			],
			mcpSource,
		);
		const shadowed = rows.find(row => row.label === "winner");
		const providerOff = rows.find(row => row.label === "provider-off");
		expect(shadowed).toMatchObject({ state: "shadowed", toggleable: false });
		expect(shadowed?.detail).toContain("Shadowed");
		expect(providerOff).toMatchObject({ state: "provider-disabled", toggleable: false });
		expect(providerOff?.detail).toContain("Provider off");
	});

	it("keeps shadowed and provider-off plugins and skills non-toggleable", () => {
		const rows = desktopExtensionRows(
			[
				extension({
					kind: "extension-module",
					name: "shadowed-plugin",
					shadowedBy: "native config",
					source: { provider: "omp-plugins", providerName: "Agent Plugins", level: "project" },
				}),
				extension({
					kind: "skill",
					name: "provider-off-skill",
					state: "disabled",
					disabledReason: "provider-disabled",
				}),
			],
			mcpSource,
		);
		const plugin = rows.find(row => row.label === "shadowed-plugin");
		const skill = rows.find(row => row.label === "provider-off-skill");
		expect(plugin).toMatchObject({ state: "shadowed", enabled: false, toggleable: false });
		expect(skill).toMatchObject({ state: "provider-disabled", enabled: false, toggleable: false });
	});
});

const stubSession = (disposed = false): AgentSession =>
	({
		isDisposed: disposed,
		sessionManager: { getCwd: () => "/tmp/desktop-extensions" },
	}) as unknown as AgentSession;

const action = (kind: string, value = "", answers: Record<string, string> = {}): DesktopAction => ({
	kind,
	value,
	answers,
});

describe("Desktop Extensions actions", () => {
	it("never reads inventory for an unknown gesture and echoes the request id", async () => {
		const result = await applyDesktopExtensionAction(
			stubSession(),
			action("extensions-unknown", "", { requestId: "r9" }),
		);
		expect(result.requestId).toBe("r9");
		expect(result.rows).toEqual([]);
		expect(result.error).toBe("Unknown extension action.");
	});

	it("rejects a toggle with no server name before reaching the runtime", async () => {
		const result = await applyDesktopExtensionAction(
			stubSession(),
			action("extensions-toggle", "", { requestId: "r10", value: "true" }),
		);
		expect(result.requestId).toBe("r10");
		expect(result.error).toBe("No MCP server was selected.");
	});

	it("rejects an unknown extension kind before reaching discovery", async () => {
		const result = await applyDesktopExtensionAction(
			stubSession(),
			action("extensions-toggle", "skill:one", { requestId: "r12", value: "false", kind: "rule" }),
		);
		expect(result.requestId).toBe("r12");
		expect(result.error).toBe("Unknown extension kind.");
	});

	it("updates the disabled list once per id without mutating its input", () => {
		const before = ["skill:one", "extension-module:two"];
		const added = nextDisabledExtensionIds(before, "extension-module:three", false);
		expect(added).toEqual(["skill:one", "extension-module:two", "extension-module:three"]);
		expect(nextDisabledExtensionIds(added, "skill:one", true)).toEqual([
			"extension-module:two",
			"extension-module:three",
		]);
		expect(nextDisabledExtensionIds(added, "extension-module:two", false)).toEqual(added);
		expect(nextDisabledExtensionIds(added, "extension-module:three", true)).toEqual([
			"skill:one",
			"extension-module:two",
		]);
		expect(before).toEqual(["skill:one", "extension-module:two"]);
	});

	it("reports a closed workspace without starting discovery", async () => {
		const result = await readDesktopExtensions(
			stubSession(true),
			action("extensions-list", "", { requestId: "r11" }),
		);
		expect(result.requestId).toBe("r11");
		expect(result.error).toBe("The workspace is closed.");
	});
});
