/**
 * The desktop pane's own Chromium. It is a normal sandboxed browser on a private,
 * OMP-owned profile; the pane receives bounded JPEG viewport frames and forwards
 * gestures, so the page is real without opening a second visible window.
 *
 * Tabs, recent addresses and the open-links preference survive restarts in the
 * active OMP profile. Chromium's own history is read through CDP instead of the
 * address bar guessing from page.url(), which keeps back/forward state honest.
 */
import * as fs from "node:fs/promises";
import * as path from "node:path";
import { getAgentDir } from "@oh-my-pi/pi-utils/dirs";
import { type FileLockHandle, isEnoent, isRecord, logger, tryAcquireFileLock, withTimeout } from "@oh-my-pi/pi-utils";
import type { Browser, CDPSession, KeyInput, Page } from "puppeteer-core";
import { gracefulKillTreeOnce } from "../../tools/browser/attach";
import {
	BROWSER_PROTOCOL_TIMEOUT_MS,
	DISABLE_AUTOMATION_CONTROLLED_ARG,
	discardOwnedProfileSessions,
	ensureChromiumExecutable,
	loadPuppeteer,
	removeUserDataDir,
	seedOwnedProfilePreferences,
	stealthIgnoreDefaultArgs,
	targetIdForPage,
} from "../../tools/browser/launch";
import { writeFileAtomically } from "../../utils/atomic-file";
import type { DesktopAction } from "./binding";

export type DesktopBrowserState = "idle" | "starting" | "ready" | "error";

export interface DesktopBrowserTab {
	id: string;
	title: string;
	url: string;
}

export interface DesktopBrowserSnapshot {
	state: DesktopBrowserState;
	error: string;
	tabs: DesktopBrowserTab[];
	activeId: string;
	recent: DesktopBrowserTab[];
	loading: boolean;
	canBack: boolean;
	canForward: boolean;
	/** Exact CDP page attach target while the active tab is live; empty otherwise. */
	agentReference: string;
}

export interface DesktopBrowserControllerOptions {
	publish: (snapshot: DesktopBrowserSnapshot) => void;
	frame: (tabId: string, data: Uint8Array) => void;
	/** Isolated browser root for tests; production follows the active OMP profile. */
	dataDir?: string;
}

interface BrowserViewport {
	width: number;
	height: number;
}

interface StoredBrowserState {
	version: 1;
	tabs: DesktopBrowserTab[];
	activeId: string;
	recent: DesktopBrowserTab[];
	viewport: BrowserViewport;
}

interface LiveTab {
	id: string;
	page: Page;
	cdp: CDPSession;
	targetId: string;
	url: string;
	title: string;
	loading: boolean;
	canBack: boolean;
	canForward: boolean;
	pressedButtons: number;
	screencast: boolean;
	hasCastFrame: boolean;
	refreshQueue: Promise<void>;
	closing: boolean;
	refreshTimer?: Timer;
	fallbackTimer?: Timer;
}

const BLANK_PAGE = "about:blank";
const STATE_VERSION = 1;
const DEFAULT_VIEWPORT: BrowserViewport = { width: 1280, height: 800 };
const MIN_VIEWPORT: BrowserViewport = { width: 320, height: 200 };
const MAX_VIEWPORT: BrowserViewport = { width: 1920, height: 1200 };
export const DESKTOP_BROWSER_MAX_FRAME_BYTES = 2 * 1024 * 1024;
const FRAME_INTERVAL_MS = 125;
const SCREENCAST_DELIVERY_MS = 50;
const SCREENCAST_FALLBACK_MS = 1_000;
const METADATA_POLL_MS = 500;
const TAB_REFRESH_DEBOUNCE_MS = 75;
const NAVIGATION_TIMEOUT_MS = 20_000;
const CLOSE_TIMEOUT_MS = 3_000;
const STARTUP_CANCEL_WAIT_MS = 2_000;
const PROFILE_OPEN_WAIT_MS = 1_000;
const STATE_SAVE_WAIT_MS = 2_000;
const MAX_TABS = 20;
const MAX_RECENT = 25;
const MAX_TITLE_LENGTH = 300;
const MAX_URL_LENGTH = 4096;
const HTTP_ADDRESS_RE = /^https?:\/\//i;
const IN_USE_MESSAGE =
	"The desktop browser is already open in another OMP window. Close that window's Browser pane and try again.";
const ownedProfileLocks = new Set<string>();

const LOOPBACK_HOST_RE = /^(?:localhost|[^.]+\.localhost|127(?:\.\d{1,3}){3}|0\.0\.0\.0|\[::1\]|::1)$/i;
const PRIVATE_IP_RE =
	/^(?:10(?:\.\d{1,3}){3}|192\.168(?:\.\d{1,3}){2}|172\.(?:1[6-9]|2\d|3[01])(?:\.\d{1,3}){2}|169\.254(?:\.\d{1,3}){2})$/;

function errorText(error: unknown): string {
	const text = error instanceof Error ? error.message : String(error);
	return text.split("\n")[0]?.slice(0, 400) || "The browser action failed.";
}

function clipped(text: string, max: number): string {
	return text.length > max ? text.slice(0, max) : text;
}

function boundedJpeg(data: string): Uint8Array | undefined {
	if (!data || data.length > (DESKTOP_BROWSER_MAX_FRAME_BYTES * 4) / 3 + 4) return undefined;
	const bytes = Buffer.from(data, "base64");
	return bytes.byteLength > DESKTOP_BROWSER_MAX_FRAME_BYTES ? undefined : bytes;
}

function bareHost(value: string): string {
	const authority = value.split(/[/?#]/, 1)[0] ?? value;
	const withoutPort = authority.replace(/:\d+$/, "");
	return withoutPort.replace(/^\[|\]$/g, "").toLowerCase();
}

function isLocalHostname(hostname: string): boolean {
	const host = hostname.replace(/^\[|\]$/g, "").toLowerCase();
	return LOOPBACK_HOST_RE.test(host) || PRIVATE_IP_RE.test(host) || host.endsWith(".local");
}

function defaultSchemeFor(value: string): "http" | "https" {
	return isLocalHostname(bareHost(value)) ? "http" : "https";
}

/**
 * Turn an address-bar entry into a navigable HTTP(S) URL. The pane never
 * receives file:, data:, javascript: or browser-internal schemes; about:blank
 * is the one blank page it owns itself.
 */
export function normalizeBrowserAddress(raw: string): string {
	const value = raw.trim();
	if (!value) throw new Error("Enter an HTTP or HTTPS address.");
	if (value.toLowerCase() === BLANK_PAGE) return BLANK_PAGE;

	const scheme = /^([a-z][a-z0-9+.-]*):/i.exec(value)?.[1]?.toLowerCase();
	if (scheme && scheme !== "http" && scheme !== "https") {
		// `localhost:3000` and `example.com:8080` are host:port entries, not schemes.
		const hostLike = scheme === "localhost" || scheme.includes(".");
		if (!hostLike) {
			throw new Error(`Only HTTP and HTTPS addresses can open in the browser, not ${scheme}: URLs.`);
		}
	}

	let candidate = value;
	if (scheme === "http" || scheme === "https") {
		candidate = value;
	} else if (scheme && (scheme === "localhost" || scheme.includes("."))) {
		candidate = `${defaultSchemeFor(value)}://${value}`;
	} else if (value.startsWith("//")) {
		candidate = `https:${value}`;
	} else {
		candidate = `${defaultSchemeFor(value)}://${value}`;
	}

	let parsed: URL;
	try {
		parsed = new URL(candidate);
	} catch {
		throw new Error("That is not a valid HTTP or HTTPS address.");
	}
	if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
		throw new Error("Only HTTP and HTTPS addresses can open in the browser.");
	}
	if (!parsed.hostname) throw new Error("Enter an address with a host name.");
	if (parsed.username || parsed.password) {
		throw new Error("Remove credentials from the browser address.");
	}
	return parsed.toString();
}

/** Never persist or show a URL's embedded credentials. */
function withoutCredentials(url: string): string {
	try {
		const parsed = new URL(url);
		if (!parsed.username && !parsed.password) return url;
		parsed.username = "";
		parsed.password = "";
		return parsed.toString();
	} catch {
		return url;
	}
}

/** Clamp native viewport reports to what the pane can deliver as a bounded frame. */
export function clampBrowserViewport(width: unknown, height: unknown, fallback: BrowserViewport): BrowserViewport {
	const parse = (value: unknown, current: number, min: number, max: number): number => {
		const number = typeof value === "number" ? value : typeof value === "string" ? Number(value) : Number.NaN;
		if (!Number.isFinite(number) || number <= 0) return current;
		return Math.min(max, Math.max(min, Math.round(number)));
	};
	return {
		width: parse(width, fallback.width, MIN_VIEWPORT.width, MAX_VIEWPORT.width),
		height: parse(height, fallback.height, MIN_VIEWPORT.height, MAX_VIEWPORT.height),
	};
}

/** Chromium argv for the pane. Sandbox flags are deliberately absent. */
export function desktopBrowserChromiumArgs(profileDir: string, viewport: BrowserViewport): string[] {
	return [
		`--user-data-dir=${profileDir}`,
		`--window-size=${viewport.width},${viewport.height}`,
		"--force-device-scale-factor=1",
		"--no-first-run",
		"--no-default-browser-check",
		"--disable-session-crashed-bubble",
		"--hide-crash-restore-bubble",
		DISABLE_AUTOMATION_CONTROLLED_ARG,
	];
}

/** Exact browser-tool attach call for the OMP-owned tab: HTTP CDP endpoint plus target id. */
export function desktopBrowserAgentReference(browserWsEndpoint: string, targetId: string): string {
	if (!browserWsEndpoint || !targetId) return "";
	try {
		const endpoint = new URL(browserWsEndpoint);
		if (endpoint.protocol !== "ws:" && endpoint.protocol !== "wss:") return "";
		const httpOrigin = `${endpoint.protocol === "wss:" ? "https:" : "http:"}//${endpoint.host}`;
		return `browser.open({ app: ${JSON.stringify(httpOrigin)}, target: ${JSON.stringify(targetId)} })`;
	} catch {
		return "";
	}
}

function tabTitle(url: string, title: string): string {
	const clean = title.trim();
	if (clean) return clean;
	if (url === BLANK_PAGE) return "New Tab";
	try {
		return new URL(url).host || "New Tab";
	} catch {
		return "New Tab";
	}
}

function readStoredTab(value: unknown): DesktopBrowserTab | null {
	if (!isRecord(value)) return null;
	const id = typeof value.id === "string" ? value.id : "";
	if (!id) return null;
	let url: string;
	try {
		url = typeof value.url === "string" ? normalizeBrowserAddress(value.url) : "";
	} catch {
		return null;
	}
	if (!url || url.length > MAX_URL_LENGTH) return null;
	const title = typeof value.title === "string" ? clipped(value.title, MAX_TITLE_LENGTH) : "";
	return { id, title: tabTitle(url, title), url };
}

function readStoredState(raw: unknown): StoredBrowserState | null {
	if (!isRecord(raw) || raw.version !== STATE_VERSION) return null;
	const tabs: DesktopBrowserTab[] = [];
	const tabIds = new Set<string>();
	if (Array.isArray(raw.tabs)) {
		for (const entry of raw.tabs) {
			const tab = readStoredTab(entry);
			if (!tab || tabIds.has(tab.id)) continue;
			tabIds.add(tab.id);
			tabs.push(tab);
			if (tabs.length >= MAX_TABS) break;
		}
	}
	const recent: DesktopBrowserTab[] = [];
	const recentUrls = new Set<string>();
	if (Array.isArray(raw.recent)) {
		for (const entry of raw.recent) {
			const tab = readStoredTab(entry);
			if (!tab || recentUrls.has(tab.url) || !HTTP_ADDRESS_RE.test(tab.url)) continue;
			recentUrls.add(tab.url);
			recent.push(tab);
			if (recent.length >= MAX_RECENT) break;
		}
	}
	const storedActiveId = typeof raw.activeId === "string" ? raw.activeId : "";
	const activeId =
		storedActiveId && tabs.some(tab => tab.id === storedActiveId) ? storedActiveId : (tabs[0]?.id ?? "");
	const viewport = isRecord(raw.viewport)
		? clampBrowserViewport(raw.viewport.width, raw.viewport.height, DEFAULT_VIEWPORT)
		: DEFAULT_VIEWPORT;
	return {
		version: STATE_VERSION,
		tabs,
		activeId,
		recent,
		viewport,
	};
}

async function pathExists(target: string): Promise<boolean> {
	try {
		await fs.stat(target);
		return true;
	} catch (error) {
		if (isEnoent(error)) return false;
		throw error;
	}
}

export class DesktopBrowserController {
	readonly #publishSnapshot: (snapshot: DesktopBrowserSnapshot) => void;
	readonly #sendFrame: (tabId: string, data: Uint8Array) => void;
	readonly #dataDir: string;
	readonly #profileDir: string;
	readonly #statePath: string;
	readonly #lockTarget: string;
	#tabs: DesktopBrowserTab[] = [];
	#recent: DesktopBrowserTab[] = [];
	#activeId = "";
	#viewport: BrowserViewport = { ...DEFAULT_VIEWPORT };
	#state: DesktopBrowserState = "idle";
	#error = "";
	#visible = false;
	#disposed = false;
	#browser: Browser | undefined;
	#browserWsEndpoint = "";
	#live = new Map<string, LiveTab>();
	#startPromise: Promise<void> | undefined;
	#launchAbort: AbortController | undefined;
	#profilePromise: Promise<boolean> | undefined;
	#profileOpened = false;
	#lock: FileLockHandle | undefined;
	#profileOperation: Promise<void> | undefined;
	#frameTimer: Timer | undefined;
	#frameDeliveryTimer: Timer | undefined;
	#latestFrame: { tabId: string; data: Uint8Array } | undefined;
	#previewTabId = "";
	#previewGeneration = 0;
	#frameInFlight = false;
	#lastMetadataPoll = 0;
	#saveChain: Promise<void> = Promise.resolve();
	#lastSaved = "";

	constructor(options: DesktopBrowserControllerOptions) {
		this.#publishSnapshot = options.publish;
		this.#sendFrame = options.frame;
		const customDataDir = options.dataDir !== undefined;
		this.#dataDir = path.resolve(options.dataDir ?? path.join(getAgentDir(), "desktop", "browser"));
		this.#profileDir = path.join(this.#dataDir, "profile");
		this.#statePath = path.join(this.#dataDir, "state.json");
		// The profile may not exist yet; its lock lives in the owning OMP profile directory
		// (or beside an explicitly isolated data directory) so ownership precedes all writes.
		this.#lockTarget = path.join(customDataDir ? this.#dataDir : getAgentDir(), "desktop-browser-owner");
	}

	async handle(action: DesktopAction): Promise<void> {
		while (this.#profileOperation && action.kind !== "browser-hide") {
			await this.#profileOperation.catch(() => undefined);
		}
		if (this.#disposed) return;
		try {
			switch (action.kind) {
				case "browser-show":
					await this.#show();
					return;
				case "browser-hide":
					this.#hide();
					return;
				case "browser-refresh":
					await this.#refresh();
					return;
				case "browser-new-tab":
					await this.#newTab(action.value);
					return;
				case "browser-select-tab":
					await this.#selectTab(action.value);
					return;
				case "browser-close-tab":
					await this.#closeTab(action.value);
					return;
				case "browser-navigate":
					await this.#navigate(action.value);
					return;
				case "browser-back":
					await this.#historyStep(-1);
					return;
				case "browser-forward":
					await this.#historyStep(1);
					return;
				case "browser-reload":
					await this.#reload();
					return;
				case "browser-viewport":
					await this.#setViewport(action.answers);
					return;
				case "browser-input":
					await this.#input(action);
					return;
				case "browser-stop":
					await this.#stop();
					return;
				case "browser-shutdown":
					await this.#withProfileOperation(() => this.#shutdown());
					return;
				case "browser-clear":
					await this.#withProfileOperation(() => this.#clear(action.answers));
					return;
				default:
					return;
			}
		} catch (error) {
			this.#fail(error);
		}
	}

	async close(): Promise<void> {
		if (this.#disposed) return;
		this.#disposed = true;
		this.#visible = false;
		this.#stopPreview();
		this.#launchAbort?.abort();
		await this.#profileOperation?.catch(() => undefined);
		const closing = this.#closeBrowser();
		const startup = this.#startPromise;
		if (startup) {
			await withTimeout(startup, STARTUP_CANCEL_WAIT_MS, "Startup cancellation timed out").catch(() => undefined);
		}
		const profile = this.#profilePromise;
		if (profile) {
			await withTimeout(profile, PROFILE_OPEN_WAIT_MS, "Profile open timed out").catch(() => undefined);
		}
		await closing;
		if (this.#lock && this.#profileOpened) {
			await withTimeout(this.#persist(), STATE_SAVE_WAIT_MS, "State save timed out").catch(error =>
				logger.warn("Could not save desktop browser state", { error }),
			);
		}
		this.#releaseProfileLock();
		this.#publish();
	}

	#snapshot(): DesktopBrowserSnapshot {
		const active = this.#activeLiveTab();
		return {
			state: this.#state,
			error: this.#error,
			tabs: this.#tabs.map(tab => ({ ...tab })),
			activeId: this.#activeId,
			recent: this.#recent.map(tab => ({ ...tab })),
			loading: active?.loading ?? false,
			canBack: active?.canBack ?? false,
			canForward: active?.canForward ?? false,
			agentReference: active ? desktopBrowserAgentReference(this.#browserWsEndpoint, active.targetId) : "",
		};
	}

	#publish(): void {
		try {
			this.#publishSnapshot(this.#snapshot());
		} catch (error) {
			logger.warn("Could not publish desktop browser snapshot", { error: errorText(error) });
		}
	}

	#fail(error: unknown): void {
		this.#error = errorText(error);
		logger.debug("Desktop browser action failed", { error: this.#error });
		this.#publish();
	}

	#activeTab(): DesktopBrowserTab | undefined {
		return this.#tabs.find(tab => tab.id === this.#activeId);
	}

	#activeLiveTab(): LiveTab | undefined {
		return this.#activeId ? this.#live.get(this.#activeId) : undefined;
	}

	#tabMetadata(id: string): DesktopBrowserTab | undefined {
		return this.#tabs.find(tab => tab.id === id);
	}

	#openProfile(): Promise<boolean> {
		if (this.#profileOpened && this.#lock) return Promise.resolve(true);
		if (this.#profilePromise) return this.#profilePromise;
		const opening = (async () => {
			if (this.#disposed) return false;
			try {
				if (ownedProfileLocks.has(this.#lockTarget)) {
					this.#state = "error";
					this.#error = IN_USE_MESSAGE;
					return false;
				}
				const lock = tryAcquireFileLock(this.#lockTarget);
				if (!lock) {
					this.#state = "error";
					this.#error = IN_USE_MESSAGE;
					return false;
				}
				ownedProfileLocks.add(this.#lockTarget);
				if (this.#disposed) {
					lock.release();
					ownedProfileLocks.delete(this.#lockTarget);
					return false;
				}
				this.#lock = lock;
				await this.#loadState();
				if (this.#disposed) {
					this.#releaseProfileLock();
					return false;
				}
				this.#profileOpened = true;
				this.#error = "";
				if (this.#state === "error") this.#state = "idle";
				return true;
			} catch (error) {
				this.#releaseProfileLock();
				this.#state = "error";
				this.#error = `The desktop browser data could not be opened: ${errorText(error)}`;
				logger.warn("Could not open desktop browser data", { error: errorText(error) });
				return false;
			}
		})();
		const wrapped = opening.finally(() => {
			this.#profilePromise = undefined;
		});
		this.#profilePromise = wrapped;
		return wrapped;
	}

	async #requireProfile(): Promise<void> {
		if (!(await this.#openProfile())) throw new Error(this.#error || IN_USE_MESSAGE);
	}

	#releaseProfileLock(): void {
		if (!this.#lock) return;
		this.#lock.release();
		this.#lock = undefined;
		this.#profileOpened = false;
		ownedProfileLocks.delete(this.#lockTarget);
	}

	async #loadState(): Promise<void> {
		try {
			const raw: unknown = await Bun.file(this.#statePath).json();
			const restored = readStoredState(raw);
			if (!restored) return;
			this.#tabs = restored.tabs;
			this.#activeId = restored.activeId;
			this.#recent = restored.recent;
			this.#viewport = restored.viewport;
			this.#lastSaved = this.#serialize();
		} catch (error) {
			if (!isEnoent(error) && !(error instanceof SyntaxError)) {
				logger.warn("Could not read desktop browser state", { error: errorText(error) });
			}
		}
	}

	#serialize(): string {
		const state: StoredBrowserState = {
			version: STATE_VERSION,
			tabs: this.#tabs.map(tab => ({ ...tab })),
			activeId: this.#activeId,
			recent: this.#recent.map(tab => ({ ...tab })),
			viewport: { ...this.#viewport },
		};
		return JSON.stringify(state);
	}

	async #persist(force = false): Promise<void> {
		const lock = this.#lock;
		if (!lock || !this.#profileOpened) throw new Error(IN_USE_MESSAGE);
		const payload = this.#serialize();
		if (!force && payload === this.#lastSaved) return;
		const write = async () => {
			if (this.#lock !== lock) return;
			await fs.mkdir(this.#dataDir, { recursive: true });
			await writeFileAtomically(this.#statePath, `${payload}\n`);
			this.#lastSaved = payload;
		};
		const queued = this.#saveChain.then(write, write);
		this.#saveChain = queued.then(
			() => undefined,
			() => undefined,
		);
		return queued;
	}

	#saveSoon(): void {
		void this.#persist().catch(error =>
			logger.warn("Could not save desktop browser state", { error: errorText(error) }),
		);
	}

	#newTabMetadata(url: string, activate = true): DesktopBrowserTab {
		const tab: DesktopBrowserTab = {
			id: `tab-${crypto.randomUUID()}`,
			title: tabTitle(url, ""),
			url,
		};
		this.#tabs.push(tab);
		if (activate) this.#activeId = tab.id;
		return tab;
	}

	#selectFallbackTab(removedIndex: number): void {
		this.#activeId = this.#tabs[Math.min(removedIndex, this.#tabs.length - 1)]?.id ?? "";
	}

	#removeTabMetadata(id: string, recordRecent: boolean): void {
		const index = this.#tabs.findIndex(tab => tab.id === id);
		if (index === -1) return;
		const [removed] = this.#tabs.splice(index, 1);
		const live = this.#live.get(id);
		if (live) {
			clearTimeout(live.refreshTimer);
			this.#live.delete(id);
		}
		if (recordRecent && removed) {
			const current = live ? { ...removed, url: live.url, title: live.title } : removed;
			this.#recordRecent(current);
		}
		if (this.#activeId === id) this.#selectFallbackTab(index);
	}

	#recordRecent(tab: DesktopBrowserTab): void {
		if (!HTTP_ADDRESS_RE.test(tab.url)) return;
		const existing = this.#recent.find(entry => entry.url === tab.url);
		if (existing) {
			existing.title = tab.title || existing.title;
			this.#recent = [existing, ...this.#recent.filter(entry => entry !== existing)];
			return;
		}
		this.#recent.unshift({
			id: `recent-${crypto.randomUUID()}`,
			title: tab.title || tabTitle(tab.url, ""),
			url: tab.url,
		});
		if (this.#recent.length > MAX_RECENT) this.#recent.length = MAX_RECENT;
	}

	async #show(): Promise<void> {
		await this.#requireProfile();
		if (this.#disposed) return;
		this.#visible = true;
		const ready = await this.#ensureBrowser();
		if (!ready || this.#disposed) return;
		this.#startPreview();
		this.#publish();
	}

	#hide(): void {
		this.#visible = false;
		this.#stopPreview();
	}

	async #refresh(): Promise<void> {
		// Preferences and a read-only view of the last saved tabs; owning the
		// profile starts only when the pane actually opens or changes it.
		if (!this.#profileOpened && this.#error === IN_USE_MESSAGE) await this.#openProfile();
		if (!this.#profileOpened) await this.#loadState();
		if (this.#state === "ready") {
			const active = this.#activeLiveTab();
			if (active) await this.#refreshTab(active, false);
		}
		this.#publish();
	}

	async #ensureBrowser(): Promise<boolean> {
		while (!this.#disposed) {
			if (this.#profileOperation) {
				await this.#profileOperation.catch(() => undefined);
			} else if (!this.#profileOpened) {
				await this.#requireProfile();
			} else {
				break;
			}
		}
		if (this.#disposed) return false;
		if (this.#browser && this.#state === "ready") return true;
		if (this.#startPromise) {
			await this.#startPromise;
			return !this.#disposed && this.#state === "ready" && this.#browser !== undefined;
		}
		this.#state = "starting";
		this.#error = "";
		this.#publish();
		const start = this.#launchBrowser().catch(error => {
			if (this.#disposed) return;
			this.#state = "error";
			this.#error = `The desktop browser could not start: ${errorText(error)}`;
			this.#releaseProfileLock();
			logger.warn("Desktop browser launch failed", { error: errorText(error) });
			this.#publish();
		});
		this.#startPromise = start;
		try {
			await start;
		} finally {
			if (this.#startPromise === start) this.#startPromise = undefined;
		}
		return !this.#disposed && this.#isReady();
	}

	#isReady(): boolean {
		return this.#state === "ready" && this.#browser !== undefined;
	}

	async #launchBrowser(): Promise<void> {
		if (this.#disposed) return;
		await fs.mkdir(this.#profileDir, { recursive: true });
		const [puppeteer, executablePath] = await Promise.all([loadPuppeteer(), ensureChromiumExecutable()]);
		if (this.#disposed) return;
		await discardOwnedProfileSessions(this.#profileDir);
		if (this.#disposed) return;
		await seedOwnedProfilePreferences(this.#profileDir);
		if (this.#disposed) return;
		const viewport = this.#viewport;
		const controller = new AbortController();
		this.#launchAbort = controller;
		let browser: Browser;
		try {
			browser = await puppeteer.launch({
				executablePath,
				headless: true,
				defaultViewport: { width: viewport.width, height: viewport.height, deviceScaleFactor: 1 },
				args: desktopBrowserChromiumArgs(this.#profileDir, viewport),
				// Preserve Chromium's sandbox: ignore any launcher-supplied flags that remove it.
				ignoreDefaultArgs: [
					...stealthIgnoreDefaultArgs(executablePath),
					"--no-sandbox",
					"--disable-setuid-sandbox",
					"--ignore-certificate-errors",
					"--disable-popup-blocking",
				],
				protocolTimeout: BROWSER_PROTOCOL_TIMEOUT_MS,
				timeout: 30_000,
				signal: controller.signal,
				handleSIGINT: false,
				handleSIGTERM: false,
				handleSIGHUP: false,
			});
		} finally {
			if (this.#launchAbort === controller) this.#launchAbort = undefined;
		}
		if (this.#disposed) {
			await this.#closeRawBrowser(browser);
			return;
		}
		this.#browser = browser;
		this.#browserWsEndpoint = browser.wsEndpoint();
		browser.once("disconnected", () => this.#onDisconnected(browser));
		try {
			await this.#restoreTabs();
			if (this.#disposed) {
				this.#browser = undefined;
				this.#browserWsEndpoint = "";
				this.#live.clear();
				await this.#closeRawBrowser(browser);
				return;
			}
		} catch (error) {
			this.#browser = undefined;
			this.#browserWsEndpoint = "";
			this.#live.clear();
			await this.#closeRawBrowser(browser);
			throw error;
		}
		this.#state = "ready";
		this.#publish();
		if (this.#visible) this.#startPreview();
	}

	async #restoreTabs(): Promise<void> {
		if (this.#tabs.length === 0) this.#newTabMetadata(BLANK_PAGE);
		const ordered = [...this.#tabs];
		const activeIndex = ordered.findIndex(tab => tab.id === this.#activeId);
		if (activeIndex > 0) {
			const [active] = ordered.splice(activeIndex, 1);
			ordered.unshift(active);
		}
		for (const meta of ordered) {
			if (this.#disposed) return;
			let live: LiveTab;
			try {
				live = await this.#createLivePage(meta);
			} catch (error) {
				logger.warn("Could not restore a desktop browser tab", { error: errorText(error) });
				this.#tabs = this.#tabs.filter(tab => tab.id !== meta.id);
				if (this.#activeId === meta.id) this.#activeId = this.#tabs[0]?.id ?? "";
				continue;
			}
			if (this.#disposed) return;
			if (meta.url === BLANK_PAGE) {
				await this.#refreshTab(live, false);
				continue;
			}
			if (meta.id === this.#activeId) {
				await this.#loadTab(live, meta.url, true);
			} else {
				void this.#loadTab(live, meta.url, false);
			}
		}
		if (this.#live.size === 0) throw new Error("Chromium did not open a browser tab.");
		if (!this.#live.has(this.#activeId)) this.#activeId = this.#live.keys().next().value ?? "";
	}

	async #createLivePage(meta: DesktopBrowserTab): Promise<LiveTab> {
		const browser = this.#browser;
		if (!browser) throw new Error("The browser is not running.");
		return this.#bindPage(meta, await browser.newPage());
	}

	async #bindPage(meta: DesktopBrowserTab, page: Page): Promise<LiveTab> {
		let cdp: CDPSession | undefined;
		try {
			await page.setViewport({ ...this.#viewport, deviceScaleFactor: 1 });
			cdp = await page.createCDPSession();
			await cdp.send("Page.enable");
			const targetId = await targetIdForPage(page).catch(() => "");
			if (this.#disposed || this.#browser !== page.browser() || page.isClosed()) {
				throw new Error("The browser tab closed before it could be opened.");
			}
			const tab: LiveTab = {
				id: meta.id,
				page,
				cdp,
				targetId,
				url: meta.url,
				title: meta.title,
				loading: meta.url !== BLANK_PAGE,
				canBack: false,
				canForward: false,
				pressedButtons: 0,
				screencast: false,
				hasCastFrame: false,
				refreshQueue: Promise.resolve(),
				closing: false,
			};
			this.#live.set(meta.id, tab);
			this.#wireTab(tab);
			return tab;
		} catch (error) {
			await page.close().catch(() => undefined);
			await cdp?.detach().catch(() => undefined);
			throw error;
		}
	}

	#wireTab(tab: LiveTab): void {
		const schedule = () => this.#scheduleTabRefresh(tab);
		tab.page.on("framenavigated", frame => {
			if (frame !== tab.page.mainFrame()) return;
			tab.loading = true;
			this.#requestFrame();
			if (tab.id === this.#activeId) this.#publish();
			schedule();
		});
		tab.page.on("domcontentloaded", () => {
			tab.loading = false;
			schedule();
		});
		tab.page.on("load", () => {
			tab.loading = false;
			schedule();
		});
		tab.page.on("popup", page => {
			if (page) void this.#adoptPopup(tab, page);
		});
		tab.page.on("close", () => void this.#onPageClosed(tab));
		tab.page.on("error", error => {
			tab.loading = false;
			this.#error = `The page stopped responding: ${errorText(error)}`;
			this.#publish();
		});
		tab.cdp.on("Page.frameNavigated", schedule);
		tab.cdp.on("Page.navigatedWithinDocument", schedule);
		tab.cdp.on("Page.loadEventFired", () => {
			tab.loading = false;
			schedule();
		});
		tab.cdp.on("Page.screencastFrame", event => this.#onScreencastFrame(tab, event));
	}

	async #adoptPopup(opener: LiveTab, page: Page): Promise<void> {
		if (this.#disposed || this.#live.get(opener.id) !== opener || this.#tabs.length >= MAX_TABS) {
			await page.close().catch(() => undefined);
			return;
		}
		const meta = this.#newTabMetadata(withoutCredentials(page.url() || BLANK_PAGE), false);
		try {
			const tab = await this.#bindPage(meta, page);
			await this.#refreshTab(tab, false);
			if (this.#live.get(meta.id) !== tab) return;
			if (this.#visible && this.#activeId === opener.id) this.#activeId = tab.id;
			this.#recordRecent(meta);
			this.#saveSoon();
			this.#publish();
			this.#startPreview();
		} catch (error) {
			this.#removeTabMetadata(meta.id, false);
			if (!this.#disposed) this.#fail(error);
		}
	}

	#scheduleTabRefresh(tab: LiveTab): void {
		if (tab.refreshTimer !== undefined || this.#disposed) return;
		tab.refreshTimer = setTimeout(() => {
			tab.refreshTimer = undefined;
			void this.#refreshTab(tab, true);
		}, TAB_REFRESH_DEBOUNCE_MS);
	}

	#refreshTab(tab: LiveTab, publish: boolean): Promise<void> {
		const run = () => this.#readTab(tab, publish);
		const queued = tab.refreshQueue.then(run, run);
		tab.refreshQueue = queued.then(
			() => undefined,
			() => undefined,
		);
		return queued;
	}

	async #readTab(tab: LiveTab, publish: boolean): Promise<void> {
		if (this.#live.get(tab.id) !== tab || this.#disposed) return;
		const beforeUrl = tab.url;
		try {
			const documentState = await withTimeout(
				tab.page.evaluate(() => {
					const { document } = globalThis as unknown as { document: { title: string; readyState: string } };
					return { title: document.title, loading: document.readyState === "loading" };
				}),
				1_500,
				"Page state timed out",
			).catch(() => undefined);
			const history = await tab.cdp.send("Page.getNavigationHistory").catch(() => undefined);
			const current = history?.entries[history.currentIndex];
			if (this.#live.get(tab.id) !== tab || this.#disposed) return;
			const url = withoutCredentials(current?.url || tab.page.url() || tab.url);
			const canBack = history ? history.currentIndex > 0 : tab.canBack;
			const canForward = history ? history.currentIndex < history.entries.length - 1 : tab.canForward;
			const nextTitle = tabTitle(url, documentState?.title || (url === tab.url ? tab.title : ""));
			const loading = documentState?.loading ?? tab.loading;
			const loadingChanged = loading !== tab.loading;
			tab.loading = loading;
			const changed =
				tab.url !== url || tab.title !== nextTitle || tab.canBack !== canBack || tab.canForward !== canForward;
			tab.url = url;
			tab.title = nextTitle;
			tab.canBack = canBack;
			tab.canForward = canForward;
			const meta = this.#tabMetadata(tab.id);
			if (meta) {
				meta.url = url;
				meta.title = nextTitle;
				if (beforeUrl !== url) this.#recordRecent(meta);
			}
			if (changed) this.#saveSoon();
			if (publish || ((changed || loadingChanged) && tab.id === this.#activeId)) this.#publish();
		} catch (error) {
			logger.debug("Could not refresh desktop browser tab", { error: errorText(error) });
		}
	}

	async #loadTab(tab: LiveTab, url: string, report: boolean): Promise<void> {
		if (this.#disposed || this.#live.get(tab.id) !== tab) return;
		tab.loading = true;
		if (tab.id === this.#activeId) this.#publish();
		try {
			await tab.page.goto(url, { waitUntil: "domcontentloaded", timeout: NAVIGATION_TIMEOUT_MS });
		} catch (error) {
			if (report) this.#fail(error);
			else logger.debug("Could not restore desktop browser tab URL", { error: errorText(error) });
		} finally {
			tab.loading = false;
			await this.#refreshTab(tab, true);
			const meta = this.#tabMetadata(tab.id);
			if (meta && HTTP_ADDRESS_RE.test(meta.url)) this.#recordRecent(meta);
			this.#requestFrame();
		}
	}

	async #ensureActiveLive(): Promise<LiveTab> {
		let meta = this.#activeTab();
		if (!meta) {
			meta = this.#tabs.length > 0 ? this.#tabs[0]! : this.#newTabMetadata(BLANK_PAGE);
			this.#activeId = meta.id;
		}
		let live = this.#live.get(meta.id);
		if (!live) live = await this.#createLivePage(meta);
		return live;
	}

	async #navigate(url: string): Promise<void> {
		const target = normalizeBrowserAddress(url);
		await this.#requireProfile();
		const ready = await this.#ensureBrowser();
		if (!ready) return;
		const tab = await this.#ensureActiveLive();
		this.#error = "";
		await this.#loadTab(tab, target, true);
		this.#saveSoon();
	}

	async #newTab(url: string): Promise<void> {
		const target = url.trim() ? normalizeBrowserAddress(url) : BLANK_PAGE;
		await this.#requireProfile();
		if (this.#tabs.length >= MAX_TABS) throw new Error("Close a tab before opening another.");
		const ready = await this.#ensureBrowser();
		if (!ready) return;
		const meta = this.#newTabMetadata(target);
		try {
			const live = await this.#createLivePage(meta);
			this.#error = "";
			this.#publish();
			if (target === BLANK_PAGE) {
				await this.#refreshTab(live, false);
			} else {
				await this.#loadTab(live, target, true);
			}
		} catch (error) {
			this.#removeTabMetadata(meta.id, false);
			throw error;
		}
		this.#startPreview();
		this.#saveSoon();
		this.#publish();
	}

	async #selectTab(id: string): Promise<void> {
		await this.#requireProfile();
		if (!this.#tabMetadata(id)) throw new Error("That browser tab is no longer open.");
		this.#activeId = id;
		this.#error = "";
		const live = this.#live.get(id);
		if (live) {
			await live.page.bringToFront().catch(() => undefined);
			await this.#refreshTab(live, false);
			this.#startPreview();
		}
		this.#saveSoon();
		this.#publish();
	}

	async #closeTab(id: string): Promise<void> {
		await this.#requireProfile();
		if (!this.#tabMetadata(id)) throw new Error("That browser tab is no longer open.");
		const live = this.#live.get(id);
		if (live) {
			if (this.#previewTabId === id) this.#stopPreview();
			live.closing = true;
			await this.#refreshTab(live, false);
			live.closing = false;
			this.#removeTabMetadata(id, true);
			await withTimeout(live.page.close(), 2_000, "Browser tab did not close").catch(() => undefined);
			await live.cdp.detach().catch(() => undefined);
		} else {
			this.#removeTabMetadata(id, true);
		}
		this.#error = "";
		this.#saveSoon();
		this.#publish();
		await this.#showRemainingTab();
	}

	async #onPageClosed(tab: LiveTab): Promise<void> {
		if (tab.closing || this.#live.get(tab.id) !== tab) return;
		if (this.#previewTabId === tab.id) this.#stopPreview();
		this.#removeTabMetadata(tab.id, true);
		this.#saveSoon();
		this.#publish();
		await this.#showRemainingTab();
	}

	async #showRemainingTab(): Promise<void> {
		if (this.#disposed || !this.#isReady()) return;
		if (this.#tabs.length === 0) {
			await this.#newTab(BLANK_PAGE).catch(error => this.#fail(error));
		} else {
			const active = this.#activeLiveTab();
			if (this.#visible && active && this.#previewTabId !== active.id) {
				await active.page.bringToFront().catch(() => undefined);
				this.#startPreview();
			}
		}
	}

	async #historyStep(delta: -1 | 1): Promise<void> {
		await this.#requireProfile();
		if (!this.#browser || this.#state !== "ready") throw new Error("Open a browser page first.");
		const tab = this.#activeLiveTab();
		if (!tab) throw new Error("The active browser tab is not open.");
		const history = await tab.cdp.send("Page.getNavigationHistory");
		const entry = history.entries[history.currentIndex + delta];
		if (!entry) {
			this.#publish();
			return;
		}
		tab.loading = true;
		this.#error = "";
		this.#publish();
		try {
			await tab.cdp.send("Page.navigateToHistoryEntry", { entryId: entry.id });
			this.#scheduleTabRefresh(tab);
			this.#requestFrame();
		} catch (error) {
			tab.loading = false;
			throw error;
		}
	}

	async #reload(): Promise<void> {
		await this.#requireProfile();
		if (!this.#browser || this.#state !== "ready") throw new Error("Open a browser page first.");
		const tab = this.#activeLiveTab();
		if (!tab) throw new Error("The active browser tab is not open.");
		tab.loading = true;
		this.#error = "";
		this.#publish();
		try {
			await tab.page.reload({ waitUntil: "domcontentloaded", timeout: NAVIGATION_TIMEOUT_MS });
		} catch (error) {
			this.#fail(error);
		} finally {
			tab.loading = false;
			await this.#refreshTab(tab, true);
			this.#requestFrame();
		}
	}

	async #stop(): Promise<void> {
		await this.#requireProfile();
		const tab = this.#activeLiveTab();
		if (!tab) return;
		await tab.cdp.send("Page.stopLoading").catch(() => undefined);
		tab.loading = false;
		this.#publish();
	}

	async #setViewport(answers: Record<string, string>): Promise<void> {
		await this.#requireProfile();
		const next = clampBrowserViewport(answers.width, answers.height, this.#viewport);
		if (next.width === this.#viewport.width && next.height === this.#viewport.height) return;
		this.#viewport = next;
		if (this.#browser && this.#state === "ready") {
			await Promise.all(
				Array.from(this.#live.values(), tab =>
					tab.page.setViewport({ ...next, deviceScaleFactor: 1 }).catch(error => this.#fail(error)),
				),
			);
			if (this.#viewport === next) this.#restartPreview();
		}
		await this.#persist();
	}

	async #input(action: DesktopAction): Promise<void> {
		await this.#requireProfile();
		if (!this.#browser || this.#state !== "ready") throw new Error("Open a browser page first.");
		const tab = this.#activeLiveTab();
		if (!tab) throw new Error("The active browser tab is not open.");
		if (action.value && action.value !== this.#activeId) {
			throw new Error("Input can only reach the active browser tab.");
		}
		const kind = action.answers.kind?.trim().toLowerCase() ?? "";
		const x = this.#contentCoordinate(action.answers.x, this.#viewport.width);
		const y = this.#contentCoordinate(action.answers.y, this.#viewport.height);
		const button = this.#mouseButton(action.answers.button);
		const modifiers = this.#modifiers(action.answers.modifiers);
		switch (kind) {
			case "down":
			case "up":
			case "click": {
				if (x === undefined || y === undefined) throw new Error("Pointer input needs normalized coordinates.");
				if (kind === "click") {
					await this.#mouse(tab, "mousePressed", x, y, button, modifiers);
					await this.#mouse(tab, "mouseReleased", x, y, button, modifiers);
				} else {
					await this.#mouse(tab, kind === "down" ? "mousePressed" : "mouseReleased", x, y, button, modifiers);
				}
				this.#requestFrame();
				return;
			}
			case "move": {
				if (x === undefined || y === undefined) throw new Error("Pointer input needs normalized coordinates.");
				await this.#mouse(tab, "mouseMoved", x, y, "none", modifiers);
				this.#requestFrame();
				return;
			}
			case "wheel": {
				await tab.cdp.send("Input.dispatchMouseEvent", {
					type: "mouseWheel",
					x: x ?? this.#viewport.width / 2,
					y: y ?? this.#viewport.height / 2,
					deltaX: this.#number(action.answers.deltaX) ?? 0,
					deltaY: this.#number(action.answers.deltaY) ?? 0,
					buttons: tab.pressedButtons,
					modifiers,
				});
				this.#requestFrame();
				return;
			}
			case "key": {
				const key = action.answers.key?.trim();
				if (!key) throw new Error("Key input needs a key name.");
				await this.#pressKey(tab, key, modifiers);
				this.#requestFrame();
				return;
			}
			case "text": {
				const text = action.answers.text;
				if (text === undefined) throw new Error("Text input needs text.");
				if (text.length > 0) await tab.page.keyboard.sendCharacter(text);
				this.#requestFrame();
				return;
			}
			default:
				throw new Error("Unknown browser input kind.");
		}
	}

	#number(value: string | undefined): number | undefined {
		if (value === undefined || value.trim() === "") return undefined;
		const number = Number(value);
		return Number.isFinite(number) ? number : undefined;
	}

	#contentCoordinate(value: string | undefined, extent: number): number | undefined {
		const normalized = this.#number(value);
		if (normalized === undefined) return undefined;
		return Math.round(Math.min(1, Math.max(0, normalized)) * Math.max(1, extent - 1));
	}

	#mouseButton(value: string | undefined): "left" | "middle" | "right" {
		const button = value?.trim().toLowerCase();
		if (!button) return "left";
		if (button === "left" || button === "middle" || button === "right") return button;
		throw new Error("Pointer input button must be left, middle, or right.");
	}

	#modifiers(value: string | undefined): number {
		const number = value === undefined ? 0 : Number(value);
		if (!Number.isFinite(number)) return 0;
		return Math.max(0, Math.min(15, Math.trunc(number)));
	}

	#mouseButtons(button: "left" | "middle" | "right"): number {
		return button === "right" ? 2 : button === "middle" ? 4 : 1;
	}

	async #mouse(
		tab: LiveTab,
		type: "mousePressed" | "mouseReleased" | "mouseMoved",
		x: number,
		y: number,
		button: "left" | "middle" | "right" | "none",
		modifiers: number,
	): Promise<void> {
		const bit = button === "none" ? 0 : this.#mouseButtons(button);
		if (type === "mousePressed") tab.pressedButtons |= bit;
		else if (type === "mouseReleased") tab.pressedButtons &= ~bit;
		await tab.cdp.send("Input.dispatchMouseEvent", {
			type,
			x,
			y,
			button,
			buttons: tab.pressedButtons,
			clickCount: type === "mouseMoved" ? 0 : 1,
			modifiers,
		});
	}

	async #pressKey(tab: LiveTab, key: string, modifiers: number): Promise<void> {
		const held: KeyInput[] = [];
		if (modifiers & 1) held.push("Alt");
		if (modifiers & 2) held.push("Control");
		if (modifiers & 4) held.push("Meta");
		if (modifiers & 8) held.push("Shift");
		try {
			for (const modifier of held) await tab.page.keyboard.down(modifier);
			await tab.page.keyboard.press(key as KeyInput);
		} finally {
			for (const modifier of held.reverse()) await tab.page.keyboard.up(modifier).catch(() => undefined);
		}
	}

	async #withProfileOperation(run: () => Promise<void>): Promise<void> {
		if (this.#startPromise) throw new Error("Wait for the browser to finish starting first.");
		const operation = run();
		this.#profileOperation = operation;
		try {
			await operation;
		} finally {
			this.#profileOperation = undefined;
		}
	}

	async #shutdown(): Promise<void> {
		if (!this.#isReady()) return;
		this.#hide();
		await this.#closeBrowser();
		this.#error = "";
		try {
			await this.#persist();
		} finally {
			this.#releaseProfileLock();
		}
		this.#publish();
	}

	async #clear(answers: Record<string, string>): Promise<void> {
		await this.#requireProfile();
		const confirmed = answers.confirmed === "true" || answers.confirm === "true";
		if (!confirmed) throw new Error("Clearing browser data needs explicit confirmation.");
		this.#hide();
		await this.#closeBrowser();
		await removeUserDataDir(this.#profileDir);
		if (await pathExists(this.#profileDir)) {
			throw new Error("Browser data could not be cleared; close any remaining Chromium process and try again.");
		}
		this.#tabs = [];
		this.#activeId = "";
		this.#recent = [];
		this.#error = "";
		this.#state = "idle";
		await this.#persist(true);
		this.#publish();
		this.#releaseProfileLock();
	}

	#startPreview(): void {
		if (this.#disposed || !this.#visible) return;
		const tab = this.#activeLiveTab();
		if (!tab) return;
		if (
			this.#previewTabId === tab.id &&
			(tab.screencast || this.#frameTimer !== undefined || this.#frameDeliveryTimer !== undefined)
		) {
			return;
		}
		this.#stopPreview();
		this.#previewTabId = tab.id;
		void this.#startScreencast(tab, this.#previewGeneration);
	}

	#restartPreview(): void {
		this.#stopPreview();
		this.#startPreview();
	}

	#requestFrame(): void {
		const tab = this.#previewTabId ? this.#live.get(this.#previewTabId) : undefined;
		if (tab?.screencast) return;
		this.#scheduleFrame(0);
	}

	#stopPreview(): void {
		this.#previewGeneration++;
		const tab = this.#previewTabId ? this.#live.get(this.#previewTabId) : undefined;
		if (tab) {
			clearTimeout(tab.fallbackTimer);
			tab.fallbackTimer = undefined;
			if (tab.screencast) {
				tab.screencast = false;
				void tab.cdp.send("Page.stopScreencast").catch(() => undefined);
			}
		}
		this.#previewTabId = "";
		this.#latestFrame = undefined;
		clearTimeout(this.#frameDeliveryTimer);
		this.#frameDeliveryTimer = undefined;
		this.#stopFrameLoop();
	}

	async #startScreencast(tab: LiveTab, generation: number): Promise<void> {
		const active = () => generation === this.#previewGeneration;
		// A second show or resize can arrive before Chromium replies. Mark the cast
		// active before dispatch so stop sends a matching command and show does not
		// stream twice. Only the latest handshake may change the preview.
		tab.screencast = true;
		tab.hasCastFrame = false;
		try {
			await tab.cdp.send("Page.startScreencast", {
				format: "jpeg",
				quality: 70,
				maxWidth: this.#viewport.width,
				maxHeight: this.#viewport.height,
				everyNthFrame: 2,
			});
			if (!active() || tab.hasCastFrame) return;
			tab.fallbackTimer = setTimeout(() => {
				tab.fallbackTimer = undefined;
				if (!active() || tab.hasCastFrame) return;
				tab.screencast = false;
				void tab.cdp.send("Page.stopScreencast").catch(() => undefined);
				this.#scheduleFrame(0);
			}, SCREENCAST_FALLBACK_MS);
		} catch (error) {
			if (!active()) return;
			tab.screencast = false;
			logger.debug("Could not start desktop browser screencast; using screenshot frames", {
				error: errorText(error),
			});
			this.#scheduleFrame(0);
		}
	}

	#onScreencastFrame(tab: LiveTab, event: unknown): void {
		if (!isRecord(event)) return;
		const sessionId = typeof event.sessionId === "number" ? event.sessionId : undefined;
		if (sessionId !== undefined) {
			void tab.cdp.send("Page.screencastFrameAck", { sessionId }).catch(() => undefined);
		}
		if (!tab.screencast || this.#disposed || !this.#visible || tab.id !== this.#previewTabId) return;
		const { width, height } = this.#viewport;
		const metadata = event.metadata;
		if (!isRecord(metadata) || metadata.deviceWidth !== width || metadata.deviceHeight !== height) return;
		if (typeof event.data !== "string" || !event.data) return;
		const bytes = boundedJpeg(event.data);
		if (!bytes) {
			logger.debug("Desktop browser screencast frame exceeded the delivery bound");
			return;
		}
		tab.hasCastFrame = true;
		clearTimeout(tab.fallbackTimer);
		tab.fallbackTimer = undefined;
		this.#latestFrame = { tabId: tab.id, data: bytes };
		this.#scheduleFrameDelivery();
	}

	#scheduleFrameDelivery(): void {
		if (this.#disposed || !this.#visible || this.#frameDeliveryTimer !== undefined) return;
		this.#frameDeliveryTimer = setTimeout(() => {
			this.#frameDeliveryTimer = undefined;
			const pending = this.#latestFrame;
			this.#latestFrame = undefined;
			if (!pending || this.#disposed || !this.#visible || pending.tabId !== this.#activeId) return;
			try {
				this.#sendFrame(pending.tabId, pending.data);
			} catch (error) {
				logger.warn("Could not deliver desktop browser frame", { error: errorText(error) });
			}
		}, SCREENCAST_DELIVERY_MS);
	}

	#scheduleFrame(delay: number): void {
		if (this.#disposed || !this.#visible) return;
		clearTimeout(this.#frameTimer);
		this.#frameTimer = setTimeout(() => {
			this.#frameTimer = undefined;
			this.#pumpFrame();
		}, delay);
	}

	#stopFrameLoop(): void {
		if (this.#frameTimer !== undefined) {
			clearTimeout(this.#frameTimer);
			this.#frameTimer = undefined;
		}
	}

	#pumpFrame(): void {
		if (this.#disposed || !this.#visible || this.#frameInFlight) return;
		const tab = this.#activeLiveTab();
		if (!tab) {
			this.#scheduleFrame(500);
			return;
		}
		this.#frameInFlight = true;
		const generation = this.#previewGeneration;
		void this.#captureFrame(tab, generation)
			.catch(error => logger.debug("Could not capture desktop browser frame", { error: errorText(error) }))
			.finally(() => {
				this.#frameInFlight = false;
				if (!this.#activeLiveTab()?.screencast) this.#scheduleFrame(FRAME_INTERVAL_MS);
			});
	}

	async #captureFrame(tab: LiveTab, generation: number): Promise<void> {
		const now = Date.now();
		if (now - this.#lastMetadataPoll >= METADATA_POLL_MS) {
			this.#lastMetadataPoll = now;
			void this.#refreshTab(tab, false);
		}
		const shot = await tab.cdp.send("Page.captureScreenshot", {
			format: "jpeg",
			quality: 70,
			fromSurface: true,
			captureBeyondViewport: false,
		});
		if (generation !== this.#previewGeneration || this.#activeLiveTab() !== tab || tab.screencast) return;
		const bytes = boundedJpeg(shot.data);
		if (!bytes) {
			logger.debug("Desktop browser frame exceeded the delivery bound");
			return;
		}
		try {
			this.#sendFrame(tab.id, bytes);
		} catch (error) {
			logger.warn("Could not deliver desktop browser frame", { error: errorText(error) });
		}
	}

	#onDisconnected(browser: Browser): void {
		if (this.#disposed || this.#browser !== browser) return;
		this.#browser = undefined;
		this.#browserWsEndpoint = "";
		this.#live.clear();
		this.#stopPreview();
		this.#releaseProfileLock();
		this.#state = "error";
		this.#error = "The browser closed unexpectedly.";
		this.#publish();
	}

	async #closeBrowser(): Promise<void> {
		const browser = this.#browser;
		this.#browser = undefined;
		this.#browserWsEndpoint = "";
		this.#stopPreview();
		for (const tab of this.#live.values()) {
			clearTimeout(tab.refreshTimer);
			clearTimeout(tab.fallbackTimer);
		}
		this.#live.clear();
		this.#state = "idle";
		if (browser) await this.#closeRawBrowser(browser);
	}

	async #closeRawBrowser(browser: Browser): Promise<void> {
		const pid = browser.process()?.pid;
		try {
			await withTimeout(browser.close(), CLOSE_TIMEOUT_MS, "Timed out closing the desktop browser");
		} catch (error) {
			logger.debug("Desktop browser did not close cleanly; stopping its process tree", {
				error: errorText(error),
			});
			if (pid !== undefined) await gracefulKillTreeOnce(pid).catch(() => undefined);
		}
	}
}
