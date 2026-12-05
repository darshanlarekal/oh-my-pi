/**
 * Desktop pairing: a one-use, five-minute invitation for another device's OMP
 * web client to watch or drive exactly one live chat.
 *
 * The transport is the existing encrypted OMP collab room: the desktop is the
 * host and the other device runs the real web guest. This module owns the
 * invitation lifecycle (single admission, expiry, disconnect, stop), publishes
 * only safe metadata to the native page, and never casts the desktop session
 * to the interactive terminal context.
 */
import { randomBytes } from "node:crypto";
import { logger, sanitizeText } from "@oh-my-pi/pi-utils";
import type { Settings } from "../../config/settings";
import {
	CollabHost,
	CollabHostStoppedError,
	type CollabGuestState,
	type CollabHostContext,
	CollabRelayUnavailableError,
} from "../../collab/host";
import { cfgCollabRelayUrl, cfgCollabWebUrl } from "../../collab/settings";
import type { InteractiveModeContext } from "../types";
import { encodeQr } from "../../ui/transcript/figures/qr";
import type { DesktopAction } from "./binding";
import { readDesktopContextUsage } from "./context";

/** A new invitation lives this long; after it, no device can join. */
export const PAIRING_INVITATION_TTL_MS = 5 * 60_000;
const MAX_DEVICE_NAME = 64;
const MAX_TITLE = 120;
const MAX_MESSAGE = 240;

export type DesktopPairingState = "idle" | "starting" | "waiting" | "paired" | "error";
export type DesktopPairingAccess = "view" | "control";

/** What the native Pairing page draws. `link` and `qr` exist only while waiting. */
export interface DesktopPairingSnapshot {
	state: DesktopPairingState;
	access: DesktopPairingAccess;
	title: string;
	link: string;
	/** ASCII `0`/`1` rows, no quiet zone; the native view draws the quiet zone. */
	qr: string[];
	device: string;
	message: string;
}

/**
 * The host composition pairing needs. `AgentSession` and its manager are the
 * real session objects; no interactive terminal context is involved.
 */
export interface DesktopPairingSession {
	settings: Settings;
	session: InteractiveModeContext["session"];
	sessionManager: InteractiveModeContext["sessionManager"];
}

/** Test seams only; the desktop host omits this argument. */
export interface DesktopPairingOptions {
	relayUrl?: string;
	webUrl?: string;
	invitationTtlMs?: number;
}

type Publish = (snapshot: DesktopPairingSnapshot) => void;

function errorName(error: unknown): string {
	return error instanceof Error ? error.name : "unknown";
}

function clean(value: string, limit: number): string {
	return sanitizeText(value)
		.replace(/[\u0000-\u001f\u007f]/g, " ")
		.replace(/\s+/g, " ")
		.trim()
		.slice(0, limit);
}

/** Invitation and relay URLs are capabilities; messages never carry them. */
function withoutLinks(value: string): string {
	return value.replace(/\b(?:wss?|https?):\/\/\S+/gi, "the pairing relay");
}

/** QR rows as ASCII modules; the native page supplies the four-module quiet zone. */
export function pairingQrRows(link: string): string[] {
	if (link.length === 0) return [];
	try {
		const symbol = encodeQr(link, "M");
		return symbol.modules.map(row => row.map(dark => (dark ? "1" : "0")).join(""));
	} catch (error) {
		logger.debug("Desktop pairing QR encoding failed", { error: errorName(error) });
		return [];
	}
}

function idleSnapshot(access: DesktopPairingAccess, title: string): DesktopPairingSnapshot {
	return { state: "idle", access, title, link: "", qr: [], device: "", message: "" };
}

/**
 * Owns one pairing room at a time. `stop()` is safe during startup and is
 * awaited by the desktop host before session switches and during shutdown.
 */
export class DesktopPairingController {
	#source: DesktopPairingSession;
	#publish: Publish;
	#canDrive: () => boolean;
	#options: DesktopPairingOptions;
	#state: DesktopPairingSnapshot;
	#host: CollabHost | undefined;
	#starting: Promise<void> | undefined;
	#expiry: Timer | undefined;
	/** Bumped by every start/stop; late relay callbacks compare against it. */
	#generation = 0;
	/** Random per process so two desktop windows never share a collab identity. */
	#instanceId = randomBytes(8).toString("hex");

	constructor(
		source: DesktopPairingSession,
		publish: Publish,
		canDrive: () => boolean,
		options: DesktopPairingOptions = {},
	) {
		this.#source = source;
		this.#publish = publish;
		this.#canDrive = canDrive;
		this.#options = options;
		this.#state = idleSnapshot("view", this.#title());
		this.#emit(this.#state);
	}

	async handle(action: DesktopAction): Promise<void> {
		switch (action.kind) {
			case "pairing-refresh":
				this.#refresh();
				return;
			case "pairing-start":
				await this.#start(action.value === "control" ? "control" : "view");
				return;
			case "pairing-stop":
				await this.stop("Pairing stopped.");
				return;
		}
	}

	/** Stop the room and clear the invitation. Idempotent and safe during startup. */
	async stop(reason: string): Promise<void> {
		const host = this.#host;
		const starting = this.#starting;
		// An ordinary session switch or shutdown with no invitation in flight
		// must not publish a stale "pairing ended" notice over an idle page.
		if (!host && !starting) return;
		this.#generation++;
		this.#clearExpiry();
		this.#host = undefined;
		this.#emit({
			...idleSnapshot(this.#state.access, this.#title()),
			message: clean(withoutLinks(reason), MAX_MESSAGE),
		});
		if (host) await this.#stopHost(host, reason || "Pairing stopped.");
		// A start aborted by this stop rejects inside #startNow and never
		// rejects here; awaiting it makes the parent's pre-switch await cover
		// the relay handshake as well as the room teardown.
		if (starting) await starting.catch(() => {});
	}

	#refresh(): void {
		if (this.#state.state === "starting") return;
		const title = this.#title();
		if (title === this.#state.title) return;
		this.#emit({ ...this.#state, title });
	}

	#start(access: DesktopPairingAccess): Promise<void> {
		// Both Start choices are live on the idle page; once one is connecting,
		// a second press must not rotate the room under the first handshake.
		if (this.#starting && this.#state.state === "starting") return this.#starting;
		const generation = ++this.#generation;
		const run = this.#startNow(access, generation);
		this.#starting = run;
		void run.finally(() => {
			if (this.#starting === run) this.#starting = undefined;
		});
		return run;
	}

	async #startNow(access: DesktopPairingAccess, generation: number): Promise<void> {
		const previous = this.#host;
		this.#host = undefined;
		this.#clearExpiry();
		if (previous) await this.#stopHost(previous, "Pairing restarted.");
		if (generation !== this.#generation) return;
		const title = this.#title();
		// A click that lands while the chat is switching or the window is
		// closing must not open a room against the wrong session.
		if (!this.#canDrive()) {
			this.#fail(generation, access, title, "This chat is changing. Try pairing again when it is ready.");
			return;
		}
		this.#emit({
			state: "starting",
			access,
			title,
			link: "",
			qr: [],
			device: "",
			message: "Starting a one-use pairing link…",
		});

		let relayUrl: string;
		let webUrl: string;
		try {
			const config = this.#collabConfig();
			relayUrl = config.relayUrl;
			webUrl = config.webUrl;
		} catch (error) {
			this.#fail(generation, access, title, "Check the collab relay and web URL settings.");
			logger.debug("Desktop pairing configuration failed", { error: errorName(error) });
			return;
		}
		if (relayUrl.length === 0) {
			this.#fail(generation, access, title, "No collab relay is configured. Set one in Settings.");
			return;
		}

		const ttl = this.#options.invitationTtlMs ?? PAIRING_INVITATION_TTL_MS;
		// One absolute deadline for the host admission check and the UI timer:
		// a slow relay handshake cannot leave a stale invitation on screen.
		const expiresAt = Date.now() + ttl;
		let host: CollabHost | undefined;
		try {
			host = new CollabHost(this.#hostContext(), {
				instanceId: this.#instanceId,
				access,
				guestActionsReady: this.#canDrive,
				singleGuest: true,
				expiresAt,
				publishRegistry: false,
				onGuestChange: guest => {
					if (host) this.#handleGuestChange(host, generation, guest);
				},
				onEnded: () => {
					if (host) this.#handleEnded(host, generation);
				},
			});
		} catch (error) {
			this.#fail(generation, access, title, "Could not prepare the pairing session.");
			logger.debug("Desktop pairing host construction failed", { error: errorName(error) });
			return;
		}
		if (!host) return;
		this.#host = host;

		try {
			await host.start(relayUrl, webUrl);
		} catch (error) {
			if (this.#host === host) {
				this.#host = undefined;
				const message =
					error instanceof CollabRelayUnavailableError
						? "Could not reach the collab relay. Check the relay URL and try again."
						: error instanceof CollabHostStoppedError
							? ""
							: "Could not start pairing. Check the collab relay and web URL settings.";
				if (message.length > 0) this.#fail(generation, access, title, message);
				logger.debug("Desktop pairing start failed", { error: errorName(error) });
			}
			await this.#stopHost(host, "Pairing could not start.");
			return;
		}
		if (generation !== this.#generation || this.#host !== host) {
			await this.#stopHost(host, "Pairing was replaced.");
			return;
		}
		if (Date.now() >= expiresAt) {
			await this.#expire(host, generation);
			return;
		}

		const link = access === "view" ? host.webViewLink : host.webLink;
		const minutes = Math.max(1, Math.round(ttl / 60_000));
		this.#emit({
			state: "waiting",
			access,
			title,
			link,
			qr: pairingQrRows(link),
			device: "",
			message: `Waiting for another device to join. The link works once and expires in ${minutes} minute${
				minutes === 1 ? "" : "s"
			}.`,
		});
		this.#armExpiry(host, generation, expiresAt);
	}

	#armExpiry(host: CollabHost, generation: number, expiresAt: number): void {
		this.#clearExpiry();
		this.#expiry = setTimeout(
			() => {
				this.#expiry = undefined;
				if (this.#host !== host || generation !== this.#generation || this.#state.state !== "waiting") return;
				void this.#expire(host, generation);
			},
			Math.max(0, expiresAt - Date.now()),
		);
	}

	async #expire(host: CollabHost, generation: number): Promise<void> {
		if (this.#host !== host || generation !== this.#generation) return;
		this.#host = undefined;
		this.#clearExpiry();
		this.#emit({
			state: "error",
			access: this.#state.access,
			title: this.#title(),
			link: "",
			qr: [],
			device: "",
			message: "The pairing link expired. Create a new one to pair another device.",
		});
		await this.#stopHost(host, "Pairing invitation expired.");
	}

	#handleGuestChange(host: CollabHost, generation: number, guest: CollabGuestState | undefined): void {
		if (this.#host !== host || generation !== this.#generation) return;
		if (guest) {
			this.#clearExpiry();
			const name = clean(withoutLinks(guest.name), MAX_DEVICE_NAME) || "A device";
			this.#emit({
				state: "paired",
				access: guest.canWrite ? "control" : "view",
				title: this.#title(),
				link: "",
				qr: [],
				device: name,
				message: guest.canWrite
					? `${name} can view this chat, send or steer prompts, and stop the current turn. Questions and approvals stay on this desktop.`
					: `${name} is viewing this chat. The device cannot prompt, steer, or stop the agent.`,
			});
			return;
		}
		if (this.#state.state !== "waiting" && this.#state.state !== "paired") return;
		// The host calls this from a peer lifecycle path; stopping it inline
		// would re-enter teardown. Defer, then verify the same room is still ours.
		queueMicrotask(() => {
			if (this.#host !== host || generation !== this.#generation) return;
			void this.#disconnect(host, generation);
		});
	}

	async #disconnect(host: CollabHost, generation: number): Promise<void> {
		if (this.#host !== host || generation !== this.#generation) return;
		this.#host = undefined;
		this.#clearExpiry();
		this.#emit({
			state: "idle",
			access: this.#state.access,
			title: this.#title(),
			link: "",
			qr: [],
			device: "",
			message: "The paired device disconnected. Create a new link to pair again.",
		});
		await this.#stopHost(host, "The paired device disconnected.");
	}

	#handleEnded(host: CollabHost, generation: number): void {
		if (this.#host !== host || generation !== this.#generation) return;
		this.#host = undefined;
		this.#clearExpiry();
		this.#emit({
			state: "error",
			access: this.#state.access,
			title: this.#title(),
			link: "",
			qr: [],
			device: "",
			message: "The pairing room ended because the relay connection closed. Create a new link to pair again.",
		});
	}

	#fail(generation: number, access: DesktopPairingAccess, title: string, message: string): void {
		if (generation !== this.#generation) return;
		this.#emit({ state: "error", access, title, link: "", qr: [], device: "", message });
	}

	/** Operator-level collab endpoints; project settings must not redirect pairing. */
	#collabConfig(): { relayUrl: string; webUrl: string } {
		const authority = this.#source.settings.grantAuthority();
		const relayUrl = this.#options.relayUrl ?? cfgCollabRelayUrl.get(authority) ?? "";
		const webUrl = this.#options.webUrl ?? cfgCollabWebUrl.get(authority) ?? "";
		return { relayUrl: relayUrl.trim(), webUrl: webUrl.trim() };
	}

	#hostContext(): CollabHostContext {
		const source = this.#source;
		return {
			session: source.session,
			sessionManager: source.sessionManager,
			settings: source.settings,
			showStatus: message => {
				if (this.#state.state !== "waiting" && this.#state.state !== "paired") return;
				const safe = clean(withoutLinks(message), MAX_MESSAGE);
				if (safe.length === 0 || safe === this.#state.message) return;
				this.#emit({ ...this.#state, message: safe });
			},
			statusLine: {
				facts: () => {
					const usage = readDesktopContextUsage(source.session);
					return { context: { tokens: usage.used ?? 0, window: usage.limit ?? 0 } };
				},
				setCollabStatus: () => {},
			},
			updatePendingMessagesDisplay: () => {},
		};
	}

	#title(): string {
		const title = clean(this.#source.session.sessionName ?? "", MAX_TITLE);
		return title.length > 0 ? title : "Current chat";
	}

	#emit(next: DesktopPairingSnapshot): void {
		this.#state = next;
		try {
			this.#publish(next);
		} catch (error) {
			logger.debug("Desktop pairing snapshot publish failed", { error: errorName(error) });
		}
	}

	#clearExpiry(): void {
		if (this.#expiry === undefined) return;
		clearTimeout(this.#expiry);
		this.#expiry = undefined;
	}

	async #stopHost(host: CollabHost, reason: string): Promise<void> {
		try {
			await host.stop(reason);
		} catch (error) {
			// Never include room keys, links, or session text in the log.
			logger.warn("Desktop pairing host stop failed", { error: errorName(error) });
		}
	}
}
