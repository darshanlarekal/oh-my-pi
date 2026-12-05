import { afterEach, describe, expect, it } from "bun:test";
import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import type { DesktopAction } from "../src/modes/desktop/binding";
import {
	clampBrowserViewport,
	DesktopBrowserController,
	type DesktopBrowserSnapshot,
	DESKTOP_BROWSER_MAX_FRAME_BYTES,
	desktopBrowserAgentReference,
	desktopBrowserChromiumArgs,
	normalizeBrowserAddress,
} from "../src/modes/desktop/browser";

const roots: string[] = [];
const controllers: DesktopBrowserController[] = [];

async function tempDir(label: string): Promise<string> {
	const dir = await fs.mkdtemp(path.join(os.tmpdir(), `omp-desktop-browser-${label}-`));
	roots.push(dir);
	return dir;
}

function action(kind: string, value = "", answers: Record<string, string> = {}): DesktopAction {
	return { kind, value, answers };
}

function controller(dir: string, snapshots: DesktopBrowserSnapshot[]): DesktopBrowserController {
	const instance = new DesktopBrowserController({
		publish: snapshot => snapshots.push(snapshot),
		frame: () => undefined,
		dataDir: dir,
	});
	controllers.push(instance);
	return instance;
}

function latest(snapshots: DesktopBrowserSnapshot[]): DesktopBrowserSnapshot {
	const snapshot = snapshots.at(-1);
	if (!snapshot) throw new Error("Expected a published browser snapshot");
	return snapshot;
}

async function exists(target: string): Promise<boolean> {
	try {
		await fs.stat(target);
		return true;
	} catch {
		return false;
	}
}

afterEach(async () => {
	for (const controller of controllers.splice(0)) await controller.close();
	for (const root of roots.splice(0)) await fs.rm(root, { recursive: true, force: true });
});

describe("Desktop Browser addresses", () => {
	it("accepts HTTP(S), private host:port entries, and its own blank page only", () => {
		expect(normalizeBrowserAddress("https://example.com")).toBe("https://example.com/");
		expect(normalizeBrowserAddress(" HTTP://Example.COM/docs ")).toBe("http://example.com/docs");
		expect(normalizeBrowserAddress("localhost:3000")).toBe("http://localhost:3000/");
		expect(normalizeBrowserAddress("127.0.0.1:8123/private")).toBe("http://127.0.0.1:8123/private");
		expect(normalizeBrowserAddress("example.com/docs")).toBe("https://example.com/docs");
		expect(normalizeBrowserAddress("about:blank")).toBe("about:blank");
		expect(() => normalizeBrowserAddress("https://user:secret@example.com/")).toThrow(/credentials/);
	});

	it("rejects every non-HTTP browser scheme instead of fabricating a page URL", () => {
		for (const address of [
			"javascript:alert(1)",
			"file:///etc/passwd",
			"data:text/html,<h1>hi</h1>",
			"chrome://settings",
			"about:config",
			"vbscript:msgbox(1)",
			"blob:https://example.com/id",
			"",
		]) {
			expect(() => normalizeBrowserAddress(address)).toThrow();
		}
	});
});

describe("Desktop Browser viewport and launch contract", () => {
	it("clamps native viewport reports to a bounded frame size", () => {
		const fallback = { width: 1280, height: 800 };
		expect(clampBrowserViewport("4000", "2000", fallback)).toEqual({ width: 1920, height: 1200 });
		expect(clampBrowserViewport("100", "50", fallback)).toEqual({ width: 320, height: 200 });
		expect(clampBrowserViewport("abc", "900", fallback)).toEqual({ width: 1280, height: 900 });
		expect(clampBrowserViewport("", "", fallback)).toEqual(fallback);
	});

	it("uses only an owned profile and never removes Chromium's sandbox", () => {
		const profile = "/tmp/omp-desktop-owned-profile";
		const args = desktopBrowserChromiumArgs(profile, { width: 1000, height: 700 });
		expect(args).toContain(`--user-data-dir=${profile}`);
		expect(args.filter(arg => arg.startsWith("--user-data-dir="))).toHaveLength(1);
		expect(args).toContain("--force-device-scale-factor=1");
		expect(args.some(arg => arg === "--no-sandbox" || arg === "--disable-setuid-sandbox")).toBe(false);
	});

	it("names the browser endpoint and exact target with the supported browser-tool call", () => {
		expect(desktopBrowserAgentReference("ws://127.0.0.1:4567/devtools/browser/abc", "TARGET-1")).toBe(
			'browser.open({ app: "http://127.0.0.1:4567", target: "TARGET-1" })',
		);
		expect(desktopBrowserAgentReference("ws://127.0.0.1:4567/devtools/browser/abc", "")).toBe("");
		expect(desktopBrowserAgentReference("https://127.0.0.1:4567", "TARGET-1")).toBe("");
		expect(DESKTOP_BROWSER_MAX_FRAME_BYTES).toBe(2 * 1024 * 1024);
	});
});

describe("Desktop Browser state and action boundaries", () => {
	it("restores valid tabs and recent addresses from the active profile only", async () => {
		const dir = await tempDir("restore");
		await fs.writeFile(
			path.join(dir, "state.json"),
			JSON.stringify({
				version: 1,
				tabs: [
					{ id: "tab-a", title: "Local", url: "http://127.0.0.1:9911/" },
					{ id: "tab-bad", title: "Bad", url: "javascript:alert(1)" },
					{ id: "tab-cred", title: "Credential", url: "https://user:secret@example.com/" },
					{ id: "tab-blank", title: "", url: "about:blank" },
				],
				activeId: "tab-bad",
				recent: [
					{ id: "recent-a", title: "Docs", url: "https://example.com/docs" },
					{ id: "recent-bad", title: "Bad", url: "file:///etc/passwd" },
				],
				viewport: { width: 4000, height: 100 },
			}),
		);
		const snapshots: DesktopBrowserSnapshot[] = [];
		const browser = controller(dir, snapshots);
		await browser.handle(action("browser-refresh"));
		const snapshot = latest(snapshots);
		expect(snapshot.state).toBe("idle");
		expect(snapshot.tabs.map(tab => tab.id)).toEqual(["tab-a", "tab-blank"]);
		expect(snapshot.activeId).toBe("tab-a");
		expect(snapshot.recent.map(tab => tab.url)).toEqual(["https://example.com/docs"]);
		expect(JSON.stringify(snapshot)).not.toContain("secret@example.com");
		expect(await exists(path.join(dir, "profile"))).toBe(false);
	});

	it("keeps metadata refresh and invalid addresses from launching Chromium", async () => {
		const dir = await tempDir("boundary");
		const snapshots: DesktopBrowserSnapshot[] = [];
		const browser = controller(dir, snapshots);
		await browser.handle(action("browser-refresh"));
		expect(latest(snapshots).state).toBe("idle");
		expect(await exists(path.join(dir, "profile"))).toBe(false);

		await browser.handle(action("browser-navigate", "javascript:alert(1)"));
		expect(latest(snapshots).state).toBe("idle");
		expect(latest(snapshots).error).toContain("javascript");
		expect(await exists(path.join(dir, "profile"))).toBe(false);

		await browser.handle(action("browser-new-tab", "file:///etc/passwd"));
		expect(latest(snapshots).state).toBe("idle");
		expect(latest(snapshots).tabs).toEqual([]);
		expect(await exists(path.join(dir, "profile"))).toBe(false);

		await browser.handle(action("browser-input", "", { kind: "click", x: "0.5", y: "0.5", button: "left" }));
		expect(latest(snapshots).state).toBe("idle");
		expect(latest(snapshots).error).toContain("Open a browser page");
		expect(await exists(path.join(dir, "profile"))).toBe(false);
	});

	it("requires explicit confirmation and removes only owned browser data when clearing", async () => {
		const dir = await tempDir("clear");
		await fs.mkdir(path.join(dir, "profile"), { recursive: true });
		const marker = path.join(dir, "profile", "marker");
		await fs.writeFile(marker, "owned");
		await fs.writeFile(
			path.join(dir, "state.json"),
			JSON.stringify({
				version: 1,
				tabs: [{ id: "tab-a", title: "Local", url: "http://127.0.0.1:9911/" }],
				activeId: "tab-a",
				recent: [{ id: "recent-a", title: "Docs", url: "https://example.com/docs" }],
				viewport: { width: 900, height: 600 },
			}),
		);
		const snapshots: DesktopBrowserSnapshot[] = [];
		const browser = controller(dir, snapshots);

		await browser.handle(action("browser-clear"));
		expect(latest(snapshots).error).toContain("confirmation");
		expect(await exists(marker)).toBe(true);
		expect(latest(snapshots).tabs.map(tab => tab.id)).toEqual(["tab-a"]);

		await browser.handle(action("browser-clear", "", { confirmed: "true" }));
		expect(await exists(marker)).toBe(false);
		expect(latest(snapshots).state).toBe("idle");
		expect(latest(snapshots).tabs).toEqual([]);
		expect(latest(snapshots).recent).toEqual([]);
		expect(latest(snapshots).activeId).toBe("");
	});

	it("locks one profile at a time and never overwrites another window's tabs", async () => {
		const dir = await tempDir("lock");
		await fs.mkdir(path.join(dir, "profile"), { recursive: true });
		const marker = path.join(dir, "profile", "marker");
		await fs.writeFile(marker, "owned");
		const statePath = path.join(dir, "state.json");
		await fs.writeFile(
			statePath,
			JSON.stringify({
				version: 1,
				tabs: [{ id: "tab-original", title: "Original", url: "http://127.0.0.1:9911/" }],
				activeId: "tab-original",
				recent: [],
				viewport: { width: 900, height: 600 },
			}),
		);
		const snapshotsA: DesktopBrowserSnapshot[] = [];
		const snapshotsB: DesktopBrowserSnapshot[] = [];
		const first = controller(dir, snapshotsA);
		const second = controller(dir, snapshotsB);
		await first.handle(action("browser-select-tab", "tab-original"));
		expect(latest(snapshotsA).tabs.map(tab => tab.id)).toEqual(["tab-original"]);

		await second.handle(action("browser-show"));
		expect(latest(snapshotsB).error).toContain("another OMP window");
		await second.handle(action("browser-clear", "", { confirmed: "true" }));
		expect(latest(snapshotsB).error).toContain("another OMP window");
		expect(await exists(marker)).toBe(true);
		const before = await Bun.file(statePath).text();
		await second.close();
		expect(await Bun.file(statePath).text()).toBe(before);

		await first.close();
		const third = controller(dir, snapshotsB);
		await third.handle(action("browser-select-tab", "tab-original"));
		expect(latest(snapshotsB).error).toBe("");
		expect(latest(snapshotsB).tabs.map(tab => tab.id)).toEqual(["tab-original"]);

		await third.handle(action("browser-hide"));
		await third.handle(action("browser-refresh"));
		expect(latest(snapshotsB).tabs.map(tab => tab.id)).toEqual(["tab-original"]);
	});
});
