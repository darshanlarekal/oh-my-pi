/**
 * Desktop pairing contract over the real encrypted collab transport.
 *
 * The in-memory relay runs the production `CollabHost`/`CollabSocket` sealing,
 * envelope routing, hello/welcome handshake, and write-token checks. The web
 * guest here is the same `CollabSocket` protocol the browser client speaks.
 */
import { afterEach, beforeEach, describe, expect, it } from "bun:test";
import { COLLAB_PROMPT_MESSAGE_TYPE } from "@oh-my-pi/pi-wire";
import { Settings } from "../src/config/settings";
import { importRoomKey } from "../src/collab/crypto";
import { COLLAB_PROTO, type CollabFrame, parseCollabLink } from "../src/collab/protocol";
import { CollabSocket } from "../src/collab/relay-client";
import { AgentRegistry } from "../src/registry/agent-registry";
import {
	DesktopPairingController,
	type DesktopPairingSession,
	type DesktopPairingSnapshot,
} from "../src/modes/desktop/pairing";
import { installInMemoryRelay, uninstallInMemoryRelay } from "./collab/helpers/in-memory-relay";
import { makeHostContext } from "./collab/helpers/throttled-host";

const RELAY = "ws://localhost:8788";
const WEB = "http://localhost:8788";

interface Fixture {
	source: DesktopPairingSession;
	snapshots: DesktopPairingSnapshot[];
	prompts: Array<{ message: Record<string, unknown>; options?: Record<string, unknown> }>;
	controller: DesktopPairingController;
	changed(): void;
	until(predicate: () => boolean): Promise<void>;
}

const controllers: DesktopPairingController[] = [];
const guests: CollabSocket[] = [];

beforeEach(() => {
	installInMemoryRelay();
	AgentRegistry.resetGlobalForTests();
});

afterEach(async () => {
	for (const controller of controllers.splice(0)) await controller.stop("test cleanup");
	for (const guest of guests.splice(0)) guest.close();
	uninstallInMemoryRelay();
	AgentRegistry.resetGlobalForTests();
});

function fixture(canDrive = () => true, invitationTtlMs = 60_000): Fixture {
	const seen = { notices: [] as string[], participantCounts: [] as number[] };
	const ctx = makeHostContext(
		{
			header: { type: "session", id: "pairing-fixture", timestamp: "2026-12-02T00:00:00Z", cwd: "/tmp" },
			entries: [],
		},
		seen,
	);
	const prompts: Fixture["prompts"] = [];
	let event = Promise.withResolvers<void>();
	const changed = () => {
		event.resolve();
		event = Promise.withResolvers<void>();
	};
	Object.assign(ctx.session, {
		sessionName: "Pairing fixture",
		getContextUsage: () => ({ tokens: 12, contextWindow: 1_000 }),
		promptCustomMessage: (message: Record<string, unknown>, options?: Record<string, unknown>) => {
			prompts.push({ message, options });
			changed();
			return Promise.resolve(true);
		},
	});
	const settings = Settings.isolated({ "collab.relayUrl": RELAY, "collab.webUrl": WEB });
	const snapshots: DesktopPairingSnapshot[] = [];
	const controller = new DesktopPairingController(
		{ settings, session: ctx.session, sessionManager: ctx.sessionManager },
		snapshot => {
			snapshots.push(snapshot);
			changed();
		},
		canDrive,
		{ invitationTtlMs },
	);
	controllers.push(controller);
	return {
		source: { settings, session: ctx.session, sessionManager: ctx.sessionManager },
		snapshots,
		prompts,
		controller,
		changed,
		async until(predicate) {
			while (!predicate()) await event.promise;
		},
	};
}

function latest(fixture: Fixture): DesktopPairingSnapshot {
	const snapshot = fixture.snapshots.at(-1);
	if (!snapshot) throw new Error("pairing controller published nothing");
	return snapshot;
}

async function join(fixture: Fixture, link: string, name: string, writer: boolean) {
	const parsed = parseCollabLink(link);
	if ("error" in parsed) throw new Error(parsed.error);
	const socket = new CollabSocket({
		wsUrl: parsed.wsUrl,
		role: "guest",
		key: await importRoomKey(parsed.key),
	});
	const frames: CollabFrame[] = [];
	socket.onFrame = frame => {
		frames.push(frame);
		fixture.changed();
	};
	socket.onOpen = () =>
		socket.send({
			t: "hello",
			proto: COLLAB_PROTO,
			name,
			writeToken: writer && parsed.writeToken ? Buffer.from(parsed.writeToken).toString("base64url") : undefined,
		});
	socket.connect();
	guests.push(socket);
	return { socket, frames };
}

describe("DesktopPairingController", () => {
	it("admits one view-only device, draws a real QR, and refuses prompts", async () => {
		const f = fixture();
		await f.controller.handle({ kind: "pairing-start", value: "view", answers: {} });
		const waiting = latest(f);
		expect(waiting.state).toBe("waiting");
		expect(waiting.access).toBe("view");
		expect(waiting.link.length).toBeGreaterThan(0);
		expect(waiting.qr.length).toBeGreaterThan(0);
		expect(waiting.qr.every(row => row.length === waiting.qr.length && /^[01]+$/.test(row))).toBe(true);

		const guest = await join(f, waiting.link, "Phone", false);
		await f.until(() => guest.frames.some(frame => frame.t === "welcome"));
		expect(guest.frames.find(frame => frame.t === "welcome")).toMatchObject({ readOnly: true });
		await f.until(() => latest(f).state === "paired");
		expect(latest(f).link).toBe("");
		expect(latest(f).qr).toEqual([]);
		expect(latest(f).device).toBe("Phone");

		guest.socket.send({ t: "prompt", text: "run something" });
		await f.until(() => guest.frames.some(frame => frame.t === "error" && frame.message.includes("read-only")));
		expect(f.prompts).toHaveLength(0);
		expect(latest(f).message).toContain("cannot prompt");
	});

	it("lets one control device prompt and never leaks session frames to a second guest", async () => {
		const f = fixture();
		await f.controller.handle({ kind: "pairing-start", value: "control", answers: {} });
		const waiting = latest(f);
		const first = await join(f, waiting.link, "Laptop", true);
		await f.until(() => first.frames.some(frame => frame.t === "welcome"));
		await f.until(() => latest(f).state === "paired");

		first.socket.send({ t: "prompt", text: "ship it" });
		await f.until(() => f.prompts.length === 1);
		expect(f.prompts[0]?.message).toMatchObject({
			customType: COLLAB_PROMPT_MESSAGE_TYPE,
			content: "ship it",
			details: { from: "Laptop" },
			attribution: "user",
		});
		expect(f.prompts[0]?.options).toMatchObject({ streamingBehavior: "steer" });

		const second = await join(f, waiting.link, "Intruder", true);
		await f.until(() => second.frames.some(frame => frame.t === "error" && frame.message.includes("already used")));
		expect(second.frames.some(frame => frame.t === "welcome")).toBe(false);

		// A real mirrored event reaches the admitted guest only.
		const session = f.source.session as unknown as { emitNotice: (level: string, message: string) => void };
		session.emitNotice("info", "after the second hello");
		await f.until(() => first.frames.some(frame => frame.t === "event" && frame.event.type === "notice"));
		expect(second.frames.some(frame => frame.t === "event")).toBe(false);
		expect(second.frames.some(frame => frame.t === "entry")).toBe(false);
	});

	it("revokes the room when the paired device disconnects", async () => {
		const f = fixture();
		await f.controller.handle({ kind: "pairing-start", value: "view", answers: {} });
		const guest = await join(f, latest(f).link, "Phone", false);
		await f.until(() => latest(f).state === "paired");
		guest.socket.close();
		await f.until(() => latest(f).state === "idle");
		expect(latest(f).message).toContain("disconnected");
		expect(latest(f).link).toBe("");
		expect(latest(f).device).toBe("");
	});

	it("expires an unused invitation and clears the link", async () => {
		// A zero TTL exercises the absolute deadline without a wall-clock wait:
		// the handshake finishes past expiresAt and must not publish a waiting link.
		const f = fixture(() => true, 0);
		await f.controller.handle({ kind: "pairing-start", value: "view", answers: {} });
		expect(latest(f).state).toBe("error");
		expect(latest(f).message).toContain("expired");
		expect(latest(f).link).toBe("");
		expect(latest(f).qr).toEqual([]);
	});

	it("cancels a start that is still connecting", async () => {
		const f = fixture();
		const starting = f.controller.handle({ kind: "pairing-start", value: "control", answers: {} });
		const stopping = f.controller.stop("Pairing cancelled.");
		await Promise.allSettled([starting, stopping]);
		expect(latest(f).state).toBe("idle");
		expect(latest(f).link).toBe("");
	});

	it("rejects a start while the chat is changing", async () => {
		const f = fixture(() => false);
		await f.controller.handle({ kind: "pairing-start", value: "view", answers: {} });
		expect(latest(f).state).toBe("error");
		expect(latest(f).message).toContain("chat is changing");
		expect(latest(f).link).toBe("");
	});

	it("does not publish a stop notice when no room exists", async () => {
		const f = fixture();
		const before = f.snapshots.length;
		await f.controller.stop("session switched");
		expect(f.snapshots).toHaveLength(before);
		expect(latest(f).state).toBe("idle");
		expect(latest(f).message).toBe("");
	});

	it("never echoes an invitation link in a stop message", async () => {
		const f = fixture();
		await f.controller.handle({ kind: "pairing-start", value: "view", answers: {} });
		const link = latest(f).link;
		expect(link.length).toBeGreaterThan(0);
		await f.controller.stop(`switched away from ${link}`);
		expect(latest(f).state).toBe("idle");
		expect(latest(f).message).not.toContain(link);
		expect(latest(f).message).not.toContain("http");
	});
});
