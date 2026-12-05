import { MCP_EVENTS_EXTENSION, MCP_PROTOCOL_VERSION, MCPMeta } from "../../src/mcp/protocol";

export const EVENT_NAME = "build.finished";
export const EVENT_SERVER = "local-events";

export function serveMcpPushEvents() {
	const streams: {
		cursor: unknown;
		nameHeader: string | null;
		regionHeader: string | null;
		notify(method: string, params: Record<string, unknown>, id?: string | number): void;
		end(): void;
	}[] = [];
	const encoder = new TextEncoder();
	const server = Bun.serve({
		hostname: "127.0.0.1",
		port: 0,
		async fetch(request) {
			const { id, method, params } = (await request.json()) as {
				id: number;
				method: string;
				params?: Record<string, unknown>;
			};
			const reply = (result: object) =>
				Response.json({ jsonrpc: "2.0", id, result: { resultType: "complete", ...result } });
			switch (method) {
				case "server/discover":
					return reply({
						supportedVersions: [MCP_PROTOCOL_VERSION],
						capabilities: { extensions: { [MCP_EVENTS_EXTENSION]: {} } },
					});
				case "events/list":
					return reply({
						events: [
							{
								name: EVENT_NAME,
								delivery: ["push"],
								inputSchema: {
									type: "object",
									required: ["region"],
									properties: { region: { type: "string", "x-mcp-header": "Region" } },
								},
								payloadSchema: {
									type: "object",
									required: ["message"],
									properties: { message: { type: "string" } },
								},
							},
						],
					});
				case "events/stream":
					return new Response(
						new ReadableStream<Uint8Array>({
							start(controller) {
								const stream = {
									cursor: params?.cursor,
									nameHeader: request.headers.get("Mcp-Name"),
									regionHeader: request.headers.get("Mcp-Param-Region"),
									notify(name: string, data: Record<string, unknown>, subscription: string | number = id) {
										const payload = {
											jsonrpc: "2.0",
											method: `notifications/events/${name}`,
											params: { ...data, _meta: { [MCPMeta.subscriptionId]: subscription } },
										};
										controller.enqueue(encoder.encode(`data: ${JSON.stringify(payload)}\n\n`));
									},
									end() {
										controller.close();
									},
								};
								streams.push(stream);
								stream.notify("active", { cursor: params?.cursor ?? "initial", heartbeatMs: 15_000 });
							},
						}),
						{ headers: { "Content-Type": "text/event-stream" } },
					);
				default:
					return Response.json({ jsonrpc: "2.0", id, error: { code: -32601, message: "Unknown method" } });
			}
		},
	});
	return { server, streams };
}
