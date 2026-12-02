/**
 * Private bridge between the Bun agent worker and the native Rune window.
 *
 * Both threads load the same N-API addon; the controller publishes snapshots
 * through the window's frame-safe handle and receives gestures through a
 * thread-safe callback. No serialized protocol or separate process is
 * involved.
 */
import { createRequire } from "node:module";
import * as path from "node:path";
import { getAgentDir } from "@oh-my-pi/pi-utils/dirs";
import { logger } from "@oh-my-pi/pi-utils";
import { embeddedDesktopAddon } from "./embedded-addon.js";

export interface DesktopRow {
	kind: string;
	label: string;
	text: string;
	id?: string;
	summary?: string;
}

export interface DesktopChoice {
	id: string;
	label: string;
}

export interface DesktopProject {
	path: string;
	label: string;
}

export interface DesktopSession {
	id: string;
	label: string;
	group: string;
	projectPath: string;
}

export interface DesktopModel {
	id: string;
	label: string;
	provider: string;
}

export interface DesktopPreferences {
	colorScheme: string;
	tabLayout: string;
	steeringMode: string;
	titleGenerator: string;
	defaultModelId: string;
}

export interface DesktopWorkspace {
	title: string;
	projectName: string;
	projectPath: string;
	branch: string;
	activeSessionId: string;
	modelId: string;
	modelLabel: string;
	modelProvider: string;
	effortId: string;
	startOnHome: boolean;
	sessionSwitched: boolean;
	efforts: DesktopChoice[];
	sessions: DesktopSession[];
	models: DesktopModel[];
	projects: DesktopProject[];
	preferences: DesktopPreferences;
	openedProject: string;
	projectsLoading: boolean;
}

export interface DesktopField {
	id: string;
	label: string;
	kind: string;
	options: DesktopChoice[];
	value: string;
	required: boolean;
}

export interface DesktopDialog {
	id: string;
	title: string;
	fields: DesktopField[];
}

export interface DesktopAction {
	kind: string;
	value: string;
	answers: Record<string, string>;
}

export interface DesktopBinding {
	setWorkspace(workspace: DesktopWorkspace): void;
	setRows(rows: DesktopRow[]): void;
	setRow(index: number, row: DesktopRow): void;
	setBusy(busy: boolean): void;
	setSwitching(switching: boolean): void;
	setProjectOpenError(message: string): void;
	setSettingsStatus(message: string): void;
	setDialog(dialog: DesktopDialog | null): void;
	setStatus(status: string): void;
	heartbeat(): void;
	close(): void;
	exit(code: number): void;
}

export interface DesktopApp {
	run(): void;
	close(): void;
}

interface NativeAnswer {
	id: string;
	value: string;
}

interface NativeAction {
	kind: string;
	value: string;
	answers: NativeAnswer[];
}

interface NativeDesktopApp {
	run(): void;
	close(): void;
}

interface NativeDesktopController {
	setWorkspace(workspace: DesktopWorkspace): void;
	setRows(rows: DesktopRow[]): void;
	setRow(index: number, row: DesktopRow): void;
	setBusy(busy: boolean): void;
	setSwitching(switching: boolean): void;
	setProjectOpenError(message: string): void;
	setSettingsStatus(message: string): void;
	setDialog(dialog: DesktopDialog | null): void;
	setStatus(status: string): void;
	heartbeat(): void;
	close(): void;
	exit(code: number): void;
}

interface DesktopNativeModule {
	DesktopApp: new (token: string) => NativeDesktopApp;
	DesktopController: new (
		token: string,
		onAction: (error: Error | null, action: NativeAction) => void,
	) => NativeDesktopController;
}

const modules = new Map<string, DesktopNativeModule>();
const require = createRequire(import.meta.url);

function loadNative(addonPath: string): DesktopNativeModule {
	const loaded = modules.get(addonPath);
	if (loaded) return loaded;
	const module = require(addonPath) as DesktopNativeModule;
	modules.set(addonPath, module);
	return module;
}

/** Build the window half. Must be called on the Bun main thread. */
export function createDesktopApp(token: string, addonPath: string): DesktopApp {
	const native = new (loadNative(addonPath).DesktopApp)(token);
	return {
		run: () => native.run(),
		close: () => native.close(),
	};
}

/** Build the agent half, which forwards user gestures to `onAction`. */
export function createDesktopController(
	token: string,
	addonPath: string,
	onAction: (action: DesktopAction) => void,
	onError: (error: Error) => void = error => logger.error("Desktop bridge callback failed", { error: String(error) }),
): DesktopBinding {
	const native = new (loadNative(addonPath).DesktopController)(token, (error, action) => {
		if (error) {
			onError(error);
			return;
		}
		const answers: Record<string, string> = {};
		for (const answer of action.answers) answers[answer.id] = answer.value;
		try {
			onAction({ kind: action.kind, value: action.value, answers });
		} catch (thrown) {
			onError(thrown instanceof Error ? thrown : new Error(String(thrown)));
		}
	});
	return {
		setWorkspace: workspace => native.setWorkspace(workspace),
		setRows: rows => native.setRows(rows),
		setRow: (index, row) => native.setRow(index, row),
		setBusy: busy => native.setBusy(busy),
		setSwitching: switching => native.setSwitching(switching),
		setProjectOpenError: message => native.setProjectOpenError(message),
		setSettingsStatus: message => native.setSettingsStatus(message),
		setDialog: dialog => native.setDialog(dialog),
		setStatus: status => native.setStatus(status),
		heartbeat: () => native.heartbeat(),
		close: () => native.close(),
		exit: code => native.exit(code),
	};
}

/**
 * Absolute addon path shared by the main thread and its worker. In a
 * desktop-enabled compiled binary the addon is embedded compressed; the first
 * caller materializes it under the agent directory, and every later caller
 * opens that same file.
 */
export async function resolveDesktopAddonPath(): Promise<string> {
	const configured = process.env.OMP_DESKTOP_ADDON;
	if (configured) {
		if (!(await Bun.file(configured).exists())) {
			throw new Error(`OMP_DESKTOP_ADDON points to a missing file: ${configured}`);
		}
		return configured;
	}
	const platformTag = `${process.platform}-${process.arch}`;
	const filename = `omp-desktop.${platformTag}.node`;
	const candidates = [
		path.join(import.meta.dir, "../../../dist", filename),
		path.join(path.dirname(process.execPath), filename),
	];
	for (const candidate of candidates) {
		if (await Bun.file(candidate).exists()) return candidate;
	}
	if (embeddedDesktopAddon?.platformTag === platformTag) {
		const target = path.join(
			getAgentDir(),
			"native",
			`omp-desktop-${platformTag}-${embeddedDesktopAddon.file.hash}.node`,
		);
		const targetFile = Bun.file(target);
		if (!(await targetFile.exists())) {
			const frame = new Uint8Array(await Bun.file(embeddedDesktopAddon.file.zstdPath).arrayBuffer());
			await Bun.write(target, Bun.zstdDecompressSync(frame));
		}
		return target;
	}
	throw new Error(
		`The native desktop addon for ${platformTag} is missing. Build it with \`bun run build:desktop\`, ` +
			"or use a desktop-enabled omp binary.",
	);
}
