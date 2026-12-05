import { isValidJsonSchema, validateJsonSchemaValue } from "@oh-my-pi/pi-ai/utils/schema";
import { getAgentDir, isRecord, stableStringifyJson } from "@oh-my-pi/pi-utils";
import { connectToServer, disconnectServer } from "../mcp/client";
import { loadAllMCPConfigs } from "../mcp/config";
import { MCP_NO_STORE, OmpMeta } from "../mcp/host/contract";
import { MCPManager } from "../mcp/manager";
import {
	MCP_EVENT_ACTIVE,
	MCP_EVENTS_EXTENSION,
	MCP_EVENTS_LIST,
	MCP_EVENTS_STREAM,
	resultTypeOf,
} from "../mcp/protocol";
import type { MCPServerConfig, MCPServerConnection } from "../mcp/types";
import type { AuthStorage } from "./auth-storage";
import type { AutomationEventTrigger, AutomationRecord, AutomationStore } from "./automation-store";

const MAX_PAGES = 32;
const MAX_ARGS_BYTES = 8 * 1024;
const MAX_SCHEMA_BYTES = 32 * 1024;
const MAX_DATA_BYTES = 32 * 1024;
const MAX_REPLAY_MS = 60 * 60_000;
const CONNECT_MS = 15_000;
const MAX_STREAM_MS = 60_000 * 5;
const capabilities = { extensions: { [MCP_EVENTS_EXTENSION]: {} } };

interface EventDescriptor {
	name: string;
	inputSchema: Record<string, unknown>;
	payloadSchema: Record<string, unknown>;
}

/** Errors with locally authored text, safe to surface without leaking an HTTP response or headers. */
class EventSetupError extends Error {}

interface ProfileServer {
	config: MCPServerConfig;
	fingerprint: string;
}

async function profileServer(name: string): Promise<ProfileServer> {
	const { configs, sources } = await loadAllMCPConfigs(getAgentDir(), {
		enableProjectConfig: false,
		filterExa: false,
	});
	const source = sources[name];
	const config = configs[name];
	if (!Object.hasOwn(configs, name) || !config || source?.level !== "user") {
		throw new EventSetupError("Use an enabled MCP server from your OMP profile, not a project-only server.");
	}
	const fingerprint = new Bun.CryptoHasher("sha256").update(stableStringifyJson({ config, source })).digest("hex");
	return { config, fingerprint };
}

async function openEvents(
	name: string,
	config: MCPServerConfig,
	auth: AuthStorage,
	signal: AbortSignal,
): Promise<MCPServerConnection> {
	const manager = new MCPManager(getAgentDir());
	manager.setAuthStorage(auth);
	const resolved = await manager.prepareConfig(config, { signal });
	const connection = await connectToServer(name, resolved, { cwd: getAgentDir(), signal });
	if (!isRecord(connection.capabilities.extensions?.[MCP_EVENTS_EXTENSION])) {
		await disconnectServer(connection);
		throw new EventSetupError("This MCP server does not advertise MCP Events.");
	}
	return connection;
}

function schema(value: unknown): value is Record<string, unknown> {
	return isRecord(value) && Buffer.byteLength(JSON.stringify(value)) <= MAX_SCHEMA_BYTES && isValidJsonSchema(value);
}

async function eventCatalog(connection: MCPServerConnection, signal: AbortSignal): Promise<EventDescriptor[]> {
	const events = new Map<string, EventDescriptor>();
	const rejected = new Set<string>();
	const seen = new Set<string>();
	let cursor: string | undefined;
	for (let page = 0; page < MAX_PAGES; page++) {
		const response = await connection.transport.request<unknown>(
			MCP_EVENTS_LIST,
			{
				cursor,
				_meta: { [OmpMeta.cache]: MCP_NO_STORE },
			},
			{ signal, capabilities },
		);
		if (!isRecord(response) || resultTypeOf(response) !== "complete" || !Array.isArray(response.events)) {
			throw new EventSetupError("The MCP server returned an invalid event catalog.");
		}
		for (const item of response.events) {
			if (
				!isRecord(item) ||
				typeof item.name !== "string" ||
				item.name.length > 160 ||
				!item.name ||
				item.name.trim() !== item.name ||
				/\p{C}/u.test(item.name)
			)
				continue;
			if (events.has(item.name)) {
				events.delete(item.name);
				rejected.add(item.name);
			}
			if (rejected.has(item.name) || !Array.isArray(item.delivery) || !item.delivery.includes("push")) continue;
			if (!schema(item.inputSchema) || !schema(item.payloadSchema)) continue;
			events.set(item.name, { name: item.name, inputSchema: item.inputSchema, payloadSchema: item.payloadSchema });
		}
		if (response.nextCursor === undefined) return [...events.values()];
		if (typeof response.nextCursor !== "string" || seen.has(response.nextCursor)) break;
		seen.add(response.nextCursor);
		cursor = response.nextCursor;
	}
	throw new EventSetupError("The MCP event catalog could not be read to the end.");
}

function validateArgs(events: EventDescriptor[], name: string, args: Record<string, unknown>): EventDescriptor {
	const event = events.find(candidate => candidate.name === name);
	if (!event) throw new EventSetupError("The server does not list a push event with that name and a usable schema.");
	if (!validateJsonSchemaValue(event.inputSchema, args).success) {
		throw new EventSetupError("Event arguments do not match the schema published by this MCP server.");
	}
	return event;
}

async function withEventCatalog<T>(
	server: string,
	auth: AuthStorage,
	signal: AbortSignal,
	read: (events: EventDescriptor[], fingerprint: string) => T,
): Promise<T> {
	if (!server || server.length > 160) throw new EventSetupError("Enter the MCP server ID from Settings → Extensions.");
	const bounded = AbortSignal.any([signal, AbortSignal.timeout(CONNECT_MS)]);
	let connection: MCPServerConnection | undefined;
	try {
		const { config, fingerprint } = await profileServer(server);
		bounded.throwIfAborted();
		connection = await openEvents(server, config, auth, bounded);
		return read(await eventCatalog(connection, bounded), fingerprint);
	} catch (error) {
		if (error instanceof EventSetupError) throw error;
		throw new Error("Could not read MCP events. Check the server's connection and sign-in in Settings → Extensions.");
	} finally {
		if (connection) await disconnectServer(connection);
	}
}

export function listAutomationEvents(server: string, auth: AuthStorage, signal: AbortSignal): Promise<string[]> {
	return withEventCatalog(server.trim(), auth, signal, events => events.map(event => event.name));
}

export async function prepareAutomationEvent(
	server: string,
	name: string,
	raw: string,
	auth: AuthStorage,
	signal: AbortSignal,
): Promise<AutomationEventTrigger> {
	server = server.trim();
	name = name.trim();
	if (!name || name.length > 160) throw new EventSetupError("Choose a push event from the MCP server.");
	let args: unknown;
	try {
		if (Buffer.byteLength(raw) > MAX_ARGS_BYTES) throw new Error();
		args = JSON.parse(raw.trim() || "{}");
	} catch {
		throw new EventSetupError("Event arguments must be a JSON object under 8 KB.");
	}
	if (!isRecord(args)) throw new EventSetupError("Event arguments must be a JSON object.");
	const params = args;
	return withEventCatalog(server, auth, signal, (events, fingerprint) => {
		validateArgs(events, name, params);
		return { name, server, args: params, fingerprint };
	});
}

/** One leased stream. The persistent scheduler reconnects using the committed cursor. */
export async function watchAutomationEvent(
	store: AutomationStore,
	job: AutomationRecord,
	auth: AuthStorage,
	stop: AbortSignal,
): Promise<void> {
	const server = job.event_server!;
	const name = job.event_name!;
	const args: Record<string, unknown> = JSON.parse(job.event_args!);
	const controller = new AbortController();
	const signal = AbortSignal.any([stop, controller.signal]);
	const bounded = AbortSignal.any([signal, AbortSignal.timeout(CONNECT_MS)]);
	let connection: MCPServerConnection | undefined;
	let timer: NodeJS.Timeout | undefined;
	let active = false;
	let heartbeat = 30_000;
	let notice = "";
	const arm = (delay: number) => {
		clearTimeout(timer);
		timer = setTimeout(
			() => controller.abort(new EventSetupError("MCP event stream stopped responding. Retrying.")),
			delay,
		);
	};
	try {
		const { config, fingerprint } = await profileServer(server);
		if (fingerprint !== job.event_fingerprint) {
			throw new EventSetupError("MCP server configuration changed. Restore it or create a new trigger.");
		}
		connection = await openEvents(server, config, auth, bounded);
		const descriptor = validateArgs(await eventCatalog(connection, bounded), name, args);
		arm(CONNECT_MS);
		const upstream = AbortSignal.any([signal, AbortSignal.timeout(MAX_STREAM_MS)]);
		try {
			await connection.transport.request(
				MCP_EVENTS_STREAM,
				{
					name,
					arguments: args,
					cursor: job.event_cursor,
					maxAgeMs: MAX_REPLAY_MS,
					heartbeatMs: 15_000,
				},
				{
					signal: upstream,
					capabilities,
					onStreamNotification(method, params) {
						if (upstream.aborted) return;
						try {
							const cursor =
								params.cursor === null || (typeof params.cursor === "string" && params.cursor.length <= 2048)
									? params.cursor
									: undefined;
							if (method === MCP_EVENT_ACTIVE) {
								active = true;
								if (typeof params.heartbeatMs === "number" && params.heartbeatMs > 0) {
									heartbeat = Math.max(1_000, Math.min(120_000, params.heartbeatMs));
								}
								notice = params.truncated === true ? "Some events expired while offline." : "";
								if (job.event_cursor === null || params.truncated === true) store.recordEvent(job, cursor);
								store.eventStatus(job, "listening", notice);
								arm(heartbeat * 3);
								return;
							}
							if (method === "notifications/events/terminated") {
								controller.abort(new EventSetupError("The MCP server ended this subscription. Retrying."));
								return;
							}
							if (!active) return;
							if (method === "notifications/events/heartbeat") {
								arm(heartbeat * 3);
								store.recordEvent(job, cursor);
							} else if (method === "notifications/events/event") {
								if (params.name !== name) return;
								const timestamp = typeof params.timestamp === "string" ? Date.parse(params.timestamp) : NaN;
								const now = Date.now();
								if (
									typeof params.eventId !== "string" ||
									!params.eventId ||
									params.eventId.length > 512 ||
									!(timestamp >= now - MAX_REPLAY_MS && timestamp <= now + 300_000) ||
									!isRecord(params.data) ||
									Buffer.byteLength(JSON.stringify(params.data)) > MAX_DATA_BYTES ||
									!validateJsonSchemaValue(descriptor.payloadSchema, params.data).success
								) {
									store.recordEvent(job, cursor);
									store.eventStatus(job, "listening", "An invalid or expired event was ignored.");
									return;
								}
								arm(heartbeat * 3);
								store.recordEvent(job, cursor, params.eventId, now);
								store.eventStatus(job, "listening", notice);
							} else if (method === "notifications/events/error") {
								store.eventStatus(job, "listening", "The MCP server reported a temporary delivery error.");
							}
						} catch (error) {
							// Do not advance to a later cursor after a failed durable write.
							controller.abort(error);
						}
					},
				},
			);
		} catch (error) {
			if (upstream.aborted && !signal.aborted) return; // Refresh config, descriptors, and credentials periodically.
			throw error;
		}
		throw new EventSetupError("The MCP event stream ended. Retrying.");
	} catch (error) {
		if (stop.aborted) return;
		if (error instanceof EventSetupError) throw error;
		throw new Error("MCP events unavailable. Check connection and sign-in in Settings → Extensions.");
	} finally {
		clearTimeout(timer);
		if (connection) await disconnectServer(connection);
	}
}
