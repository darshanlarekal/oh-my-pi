import * as os from "node:os";
import type { InteractiveModeContext } from "../modes/types";

import { cfgCollabDisplayName } from "./settings";

/** The slice of an owning mode a display name needs. */
export type CollabDisplayNameContext = Pick<InteractiveModeContext, "settings">;

/** Display name for this process's user in collab sessions. */
export function collabDisplayName(ctx: CollabDisplayNameContext): string {
	const configured = cfgCollabDisplayName.get(ctx.settings).trim();
	if (configured) return configured;
	try {
		return os.userInfo().username;
	} catch {
		return "anonymous";
	}
}
