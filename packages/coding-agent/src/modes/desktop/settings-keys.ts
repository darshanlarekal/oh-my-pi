import { register } from "../../config/registry";

export const cfgDesktopColorScheme = register({
	id: "desktop.colorScheme",
	type: "enum",
	values: ["system", "light", "dark"] as const,
	default: "system",
});

export const cfgDesktopTabLayout = register({
	id: "desktop.tabLayout",
	type: "enum",
	values: ["top", "side", "inbox"] as const,
	default: "side",
});

/** What Enter does while the agent is working: queue the message for the next turn, or steer the current one. */
export const cfgDesktopFollowUpBehavior = register({
	id: "desktop.followUpBehavior",
	type: "enum",
	values: ["queue", "steer"] as const,
	default: "queue",
});

/** Whether Enter submits question answers, or only Ctrl+Enter does. */
export const cfgDesktopQuestionSubmit = register({
	id: "desktop.questionSubmit",
	type: "enum",
	values: ["enter", "mod-enter"] as const,
	default: "enter",
});

export const cfgDesktopKeepPanelOpen = register({
	id: "desktop.keepPanelOpen",
	type: "boolean",
	default: false,
});

const ZOOM_MIN = 80;
const ZOOM_MAX = 150;

/** Window zoom in percent. The window applies it; this setting is the persisted preference. */
export const cfgDesktopZoomPercent = register({
	id: "desktop.zoomPercent",
	type: "number",
	default: 100,
	validate: value => {
		if (value === undefined) return;
		if (typeof value !== "number" || !Number.isFinite(value) || value < ZOOM_MIN || value > ZOOM_MAX) {
			throw new Error(`Zoom must be between ${ZOOM_MIN}% and ${ZOOM_MAX}%.`);
		}
	},
	normalize: value => (value === undefined ? value : Math.round(value as number)),
});

export const cfgDesktopNotifications = register({
	id: "desktop.notifications",
	type: "boolean",
	default: false,
});

/** New sessions in a Git checkout start in their own worktree. */
export const cfgDesktopDefaultWorktree = register({
	id: "desktop.defaultWorktree",
	type: "boolean",
	default: false,
});

/** Trackpad pinch resizes the window. Off by default, as in the reference. */
export const cfgDesktopPinchToZoom = register({
	id: "desktop.pinchToZoom",
	type: "boolean",
	default: false,
});

export const cfgDesktopWrapCode = register({
	id: "desktop.wrapCode",
	type: "boolean",
	default: false,
});

export const cfgDesktopOpenLinks = register({
	id: "desktop.openLinks",
	type: "boolean",
	default: true,
});

const EMPTY_PROJECT_PATHS: readonly string[] = [];

export const cfgDesktopProjectPaths = register({
	id: "desktop.projectPaths",
	type: "array",
	default: EMPTY_PROJECT_PATHS,
});

/** Exact routed model IDs hidden from the Desktop composer, without changing session model scope. */
export const cfgDesktopHiddenModels = register({
	id: "desktop.hiddenModels",
	type: "array",
	default: [] as readonly string[],
});

export const cfgDesktopFavoriteModels = register({
	id: "desktop.favoriteModels",
	type: "array",
	default: [] as readonly string[],
});

export const cfgDesktopSessionServers = register({
	id: "desktop.sessionServers",
	type: "string",
	default: "",
});
