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

const EMPTY_PROJECT_PATHS: readonly string[] = [];

export const cfgDesktopProjectPaths = register({
	id: "desktop.projectPaths",
	type: "array",
	default: EMPTY_PROJECT_PATHS,
});
