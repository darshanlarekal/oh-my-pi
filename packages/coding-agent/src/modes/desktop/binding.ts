/** Window-side ABI for the Rune controller. Chat workers publish through a separate message port. */
import { createRequire } from "node:module";
import * as path from "node:path";
import { getAgentDir } from "@oh-my-pi/pi-utils/dirs";
import { logger } from "@oh-my-pi/pi-utils";
import type { DesktopBrowserSnapshot } from "./browser";
import type { DesktopServerSnapshot, DesktopWorktreesSnapshot } from "./maintenance";
import type { DesktopPairingSnapshot } from "./pairing";
import { embeddedDesktopAddon } from "./embedded-addon.js";
import type { DesktopAutomation } from "./automations";

export interface DesktopRow {
	kind: string;
	label: string;
	text: string;
	id?: string;
	summary?: string;
}

export interface DesktopChatPreview {
	sessionId: string;
	title: string;
	project: string;
	rows: DesktopRow[];
}

export interface DesktopActiveChat {
	workspace: DesktopWorkspace;
	rows: DesktopRow[];
	busy: boolean;
	status: string;
	usage: DesktopContextUsage;
	dialog?: DesktopDialog;
	terminal?: DesktopTerminal;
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
	sessionId: string;
	label: string;
	group: string;
	projectPath: string;
	pinned: boolean;
	archived: boolean;
}

export interface DesktopTab {
	id: string;
	sessionId: string;
	sessionFile: string;
	title: string;
	remoteAlias?: string;
	projectPath: string;
	busy: boolean;
	waiting: boolean;
	unread: boolean;
}

export interface DesktopAutomationTarget {
	key: string;
	sessionId: string;
	title: string;
	project: string;
	live: boolean;
	open: boolean;
}

export interface DesktopAutomationRow extends DesktopAutomationTarget {
	id: string;
	text: string;
	due: string;
	paused: boolean;
	background: boolean;
	cadence: string;
	lastRun: string;
	status: string;
	detail: string;
	eventState?: string;
}

export interface DesktopAutomationsDashboard {
	rows: DesktopAutomationRow[];
	targets: DesktopAutomationTarget[];
	loading: boolean;
	requestId: string;
	message: string;
	error: boolean;
	eventNames?: string[];
}

export interface DesktopSessionMatch {
	key: string;
	title: string;
	detail: string;
	server: string;
}

export interface DesktopSessionSearch {
	requestId: string;
	matches: DesktopSessionMatch[];
	pending: boolean;
	notice: string;
}

export interface DesktopModel {
	id: string;
	label: string;
	provider: string;
	providerId: string;
	hidden: boolean;
	favorite: boolean;
	free: boolean;
	recentRank?: number;
}

export interface DesktopProvider {
	id: string;
	label: string;
	connected: boolean;
	enabled: boolean;
	canSetKey: boolean;
	hasStoredKey: boolean;
	source: string;
	notice: string;
	loginMethods: DesktopChoice[];
	accounts: DesktopProviderAccount[];
}

export interface DesktopProviderAccount {
	id: string;
	label: string;
	detail: string;
	active: boolean;
	canUse: boolean;
}

export interface DesktopProviderPrompt {
	id: string;
	label: string;
	placeholder: string;
	allowEmpty: boolean;
	secret: boolean;
}

export interface DesktopProviderLogin {
	id: string;
	providerId: string;
	title: string;
	message: string;
	url: string;
	instructions: string;
	prompt?: DesktopProviderPrompt;
}

export interface DesktopPaneEntry {
	path: string;
	label: string;
	kind: string;
	status: string;
}

export interface DesktopPane {
	requestId: string;
	kind: string;
	path: string;
	entries: DesktopPaneEntry[];
	text: string;
	error: string;
	truncated: boolean;
	diffPrefix?: string;
	diffUntracked?: boolean;
}

export interface DesktopTerminal {
	id: string;
	state: string;
	lines: string[];
	status: string;
	cursorRow?: number;
	cursorCol?: number;
	selected?: string;
	shells?: { id: string; label: string }[];
}

export interface DesktopSessionSource {
	alias: string;
	project: string;
}

export interface DesktopPreferences {
	colorScheme: string;
	tabLayout: string;
	steeringMode: string;
	titleGenerator: string;
	titleModelId: string;
	defaultModelId: string;
	followUpBehavior: "queue" | "steer";
	keepPanelOpen: boolean;
	zoomPercent: number;
	notifications: boolean;
	defaultWorktree: boolean;
	pinchToZoom: boolean;
	wrapCode: boolean;
	questionSubmit: "enter" | "mod-enter";
}
export interface DesktopBrowserPreferences {
	toolEnabled: boolean;
	openLinks: boolean;
}

export interface DesktopWorkspace {
	tabId?: string;
	remote?: DesktopSessionSource;
	sessionServers?: string[];
	title: string;
	projectName: string;
	projectPath: string;
	branch: string;
	activeSessionId: string;
	sessionId: string;
	modelId: string;
	modelLabel: string;
	modelProvider: string;
	effortId: string;
	planAvailable: boolean;
	planActive: boolean;
	startOnHome: boolean;
	sessionSwitched: boolean;
	efforts: DesktopChoice[];
	sessions: DesktopSession[];
	models: DesktopModel[];
	projects: DesktopProject[];
	preferences: DesktopPreferences;
	browserPreferences: DesktopBrowserPreferences;
	openedProject: string;
	projectsLoading: boolean;
	providers: DesktopProvider[];
	version: string;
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
	tabId?: string;
}

export interface DesktopAnswer {
	id: string;
	value: string;
}

export interface DesktopContextUsage {
	used?: number;
	limit?: number;
}

export interface DesktopContextMessage {
	id: string;
	role: string;
	time: string;
}

export interface DesktopContextPage {
	requestId: string;
	fields: DesktopAnswer[];
	messages: DesktopContextMessage[];
	nextCursor: string;
	reset: boolean;
	error: string;
}

export interface DesktopContextBody {
	requestId: string;
	id: string;
	text: string;
	error: string;
}

export interface DesktopPromptHistory {
	/** Missing when /fork requests a picker rather than answering one. */
	requestId?: string;
	prompts: DesktopChoice[];
}

export interface DesktopSideQuestionTopic {
	id: string;
	title: string;
	turns: { question: string; answer: string; status: string; error?: string }[];
}

export type DesktopSideQuestionUpdate =
	| { kind: "history"; topics: DesktopSideQuestionTopic[]; error?: string }
	| { kind: "topic"; topic: DesktopSideQuestionTopic }
	| { kind: "delta"; topicId: string; text: string }
	| { kind: "open" | "submitted"; topicId?: string; error?: string }
	| { kind: "notice" | "stopped"; error: string }
	| { kind: "reset" };

export interface DesktopExtensionItem {
	id: string;
	label: string;
	kind: string;
	detail: string;
	path: string;
	state: string;
	enabled?: boolean;
	toggleable: boolean;
}

export interface DesktopExtensions {
	requestId: string;
	rows: DesktopExtensionItem[];
	configPath: string;
	error: string;
}

export interface DesktopBinding {
	setWorkspace(workspace: DesktopWorkspace): void;
	setRows(rows: DesktopRow[]): void;
	setRow(index: number, row: DesktopRow): void;
	setPromptHistory(history: DesktopPromptHistory): void;
	updateSideQuestions(update: DesktopSideQuestionUpdate): void;
	revealPrompt(rowId: string): void;
	setBusy(busy: boolean): void;
	setProjectOpenError(message: string): void;
	setSettingsStatus(message: string, section?: "providers" | "models"): void;
	setProviderLogin(login: DesktopProviderLogin | null): void;
	setSessionStatus(message: string): void;
	setSendResult(error: string): void;
	setPane(panel: DesktopPane): void;
	setTerminal(terminal: DesktopTerminal): void;
	setContextUsage(usage: DesktopContextUsage): void;
	setContextPage(page: DesktopContextPage): void;
	setContextBody(body: DesktopContextBody): void;
	setExtensions(extensions: DesktopExtensions): void;
	setPairing(pairing: DesktopPairingSnapshot): void;
	setWorktrees(worktrees: DesktopWorktreesSnapshot): void;
	setServer(server: DesktopServerSnapshot): void;
	setAutomationSchedule(sessionId: string, armed: boolean, prompts: DesktopAutomation[]): void;
	setAutomationResult(requestId: string, message: string, eventNames?: string[]): void;
	turnFinished(notify: boolean): void;
	setDialog(dialog: DesktopDialog | null): void;
	setStatus(status: string): void;
}

export interface DesktopWindowBinding extends Omit<
	DesktopBinding,
	"setSendResult" | "setAutomationSchedule" | "setAutomationResult" | "updateSideQuestions"
> {
	setAutomationsDashboard(snapshot: DesktopAutomationsDashboard): void;
	setSessionSearch(snapshot: DesktopSessionSearch): void;
	setTabs(tabs: DesktopTab[], recentlyClosed: DesktopTab[]): void;
	setTabSendResult(tabId: string, error: string): void;
	updateSideQuestions(tabId: string, update: DesktopSideQuestionUpdate): void;
	setActiveChat(chat: DesktopActiveChat): void;
	setChatPreview(preview: DesktopChatPreview): void;
	setSwitching(switching: boolean, cancelable?: boolean): void;
	setBrowser(browser: DesktopBrowserSnapshot & DesktopBrowserPreferences): void;
	setBrowserFrame(tabId: string, jpeg: Uint8Array): void;
	heartbeat(): void;
	close(): void;
}

export interface DesktopApp {
	run(): void;
	close(): void;
}

interface NativeAction {
	kind: string;
	value: string;
	answers: DesktopAnswer[];
	tabId?: string;
}

interface NativeDesktopApp {
	run(): void;
	close(): void;
}

interface DesktopNativeModule {
	DesktopApp: new (token: string) => NativeDesktopApp;
	DesktopController: new (
		token: string,
		onAction: (error: Error | null, action: NativeAction) => void,
	) => DesktopWindowBinding;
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

/** Connect the window's coordinator to the native controller. */
export function createDesktopController(
	token: string,
	addonPath: string,
	onAction: (action: DesktopAction) => void,
	onError: (error: Error) => void = error => logger.error("Desktop bridge callback failed", { error: String(error) }),
): DesktopWindowBinding {
	const native = new (loadNative(addonPath).DesktopController)(token, (error, action) => {
		if (error) {
			onError(error);
			return;
		}
		const answers: Record<string, string> = {};
		for (const answer of action.answers) answers[answer.id] = answer.value;
		try {
			onAction({ kind: action.kind, value: action.value, answers, tabId: action.tabId });
		} catch (thrown) {
			onError(thrown instanceof Error ? thrown : new Error(String(thrown)));
		}
	});
	return {
		setWorkspace: workspace => native.setWorkspace(workspace),
		setTabs: (tabs, recentlyClosed) => native.setTabs(tabs, recentlyClosed),
		setRows: rows => native.setRows(rows),
		setRow: (index, row) => native.setRow(index, row),
		setPromptHistory: history => native.setPromptHistory(history),
		updateSideQuestions: (tabId, update) => native.updateSideQuestions(tabId, update),
		revealPrompt: rowId => native.revealPrompt(rowId),
		setBusy: busy => native.setBusy(busy),
		setActiveChat: chat => native.setActiveChat(chat),
		setChatPreview: preview => native.setChatPreview(preview),
		setSwitching: (switching, cancelable) => native.setSwitching(switching, cancelable),
		setProjectOpenError: message => native.setProjectOpenError(message),
		setSettingsStatus: (message, section) => native.setSettingsStatus(message, section),
		setProviderLogin: login => native.setProviderLogin(login),
		setSessionStatus: message => native.setSessionStatus(message),
		setTabSendResult: (tabId, error) => native.setTabSendResult(tabId, error),
		setPane: panel => native.setPane(panel),
		setTerminal: terminal => native.setTerminal(terminal),
		setContextUsage: usage => native.setContextUsage(usage),
		setContextPage: page => native.setContextPage(page),
		setContextBody: body => native.setContextBody(body),
		setExtensions: extensions => native.setExtensions(extensions),
		setBrowser: browser => native.setBrowser(browser),
		setBrowserFrame: (tabId, jpeg) => native.setBrowserFrame(tabId, jpeg),
		setPairing: pairing => native.setPairing(pairing),
		setWorktrees: worktrees => native.setWorktrees(worktrees),
		setServer: server => native.setServer(server),
		setAutomationsDashboard: snapshot => native.setAutomationsDashboard(snapshot),
		setSessionSearch: snapshot => native.setSessionSearch(snapshot),
		turnFinished: notify => native.turnFinished(notify),
		setDialog: dialog => native.setDialog(dialog),
		setStatus: status => native.setStatus(status),
		heartbeat: () => native.heartbeat(),
		close: () => native.close(),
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
