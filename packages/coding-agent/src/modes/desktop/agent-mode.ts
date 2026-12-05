import type { AgentToolResult } from "@oh-my-pi/pi-agent-core";
import { logger } from "@oh-my-pi/pi-utils";
import { type PlanApprovalDetails, resolveApprovedPlan } from "../../plan-mode/approved-plan";
import { autosaveApprovedPlan } from "../../plan-mode/plan-autosave";
import { listPlanFiles, readPlanFile } from "../../plan-mode/plan-files";
import { cfgPlanDefaultOnStartup, cfgPlanEnabled } from "../../plan-mode/settings";
import type { PlanModeState } from "../../plan-mode/state";
import type { AgentSession } from "../../session/agent-session";
import { ToolError } from "../../tools/tool-errors";
import type { DesktopDialogQueue } from "./dialogs";

const DEFAULT_PLAN_PATH = "local://PLAN.md";
const MAX_REVIEW_BYTES = 64 * 1024;

type ModeSession = Pick<
	AgentSession,
	| "settings"
	| "sessionManager"
	| "restrictToolNames"
	| "isStreaming"
	| "isRunActive"
	| "hasAdmittedSubmission"
	| "getPlanModeState"
	| "setPlanModeState"
	| "setPlanProposalHandler"
	| "setPlanReferencePath"
	| "restorePlanReferenceFromHistory"
>;

/** Desktop control for the session's own Plan guards and explicit proposal approval. */
export class DesktopAgentMode {
	constructor(
		private readonly session: ModeSession,
		private readonly dialogs: Pick<DesktopDialogQueue, "present">,
		private readonly isCurrent: (sessionId: string) => boolean,
		private readonly onChange: () => void,
	) {}

	get available(): boolean {
		return cfgPlanEnabled.get(this.session.settings) && !this.session.restrictToolNames;
	}

	get planning(): boolean {
		return this.session.getPlanModeState()?.enabled === true;
	}

	restore(): void {
		const branch = this.session.sessionManager.getBranchView();
		const mode = branch.findLast(entry => entry.type === "mode_change");
		this.session.restorePlanReferenceFromHistory();
		if (this.available && mode?.mode === "plan") {
			const path = mode.data?.planFilePath;
			this.#enter({
				enabled: true,
				planFilePath: typeof path === "string" ? path : DEFAULT_PLAN_PATH,
				workflow: mode.data?.workflow === "iterative" ? "iterative" : "parallel",
				reentry: true,
			});
		} else if (
			this.available &&
			!mode &&
			cfgPlanDefaultOnStartup.get(this.session.settings) &&
			!branch.some(entry => entry.type === "message")
		) {
			this.#start();
		} else if (this.planning || mode?.mode === "plan" || mode?.mode === "plan_paused") {
			this.#leave();
		}
	}

	choose(mode: string): void {
		if (mode !== "build" && mode !== "plan") throw new Error(`Unknown agent mode: ${mode}.`);
		if (mode === "plan" && !this.available) throw new Error("Plan mode is unavailable for this session.");
		if (this.planning === (mode === "plan")) return;
		if (this.session.isStreaming || this.session.isRunActive || this.session.hasAdmittedSubmission) {
			throw new Error("Stop or finish the current turn before changing agent mode.");
		}
		if (mode === "plan") {
			this.#start();
		} else {
			this.#leave();
			this.session.sessionManager.appendModeChange("none");
		}
		this.onChange();
	}

	#start(): void {
		const state: PlanModeState = { enabled: true, planFilePath: DEFAULT_PLAN_PATH, workflow: "parallel" };
		this.#recordPlan(state);
		this.#enter(state);
	}

	#enter(state: PlanModeState): void {
		this.session.setPlanModeState(state);
		this.session.setPlanProposalHandler(title => this.#review(title));
	}

	#leave(): void {
		this.session.setPlanProposalHandler(null);
		this.session.setPlanModeState(undefined);
	}

	#recordPlan(state: PlanModeState): void {
		this.session.sessionManager.appendModeChange("plan", {
			planFilePath: state.planFilePath,
			workflow: state.workflow,
		});
	}

	async #review(title: string): Promise<AgentToolResult<PlanApprovalDetails>> {
		const state = this.session.getPlanModeState();
		if (!state?.enabled) throw new ToolError("Plan mode is not active.");
		const manager = this.session.sessionManager;
		const sessionId = manager.getSessionId();
		const fileOptions = {
			cwd: manager.getCwd(),
			localProtocolOptions: { getArtifactsDir: () => manager.getArtifactsDir(), getSessionId: () => sessionId },
		};
		const assertCurrent = (): void => {
			if (!this.isCurrent(sessionId) || this.session.getPlanModeState() !== state) {
				throw new ToolError("The session changed before the plan could be approved.");
			}
		};
		const plan = await resolveApprovedPlan({
			suppliedTitle: title,
			statePlanFilePath: state.planFilePath,
			readPlan: url => readPlanFile(url, fileOptions),
			listPlanFiles: () => listPlanFiles(fileOptions),
		});
		assertCurrent();
		const { planFilePath, planContent } = plan;
		if (Buffer.byteLength(planContent, "utf8") > MAX_REVIEW_BYTES) {
			throw new ToolError(
				"The plan is too large to review in Desktop. Shorten it to 64 KiB or less and propose it again.",
			);
		}
		const result = await this.dialogs.present({
			title: `Review plan: ${plan.title}`,
			fields: [
				{ id: "plan", kind: "markdown", label: planFilePath, options: [], value: planContent, required: false },
				{
					id: "decision",
					kind: "select",
					label: "Plan decision",
					options: [
						{ id: "refine", label: "Request changes" },
						{ id: "approve", label: "Approve and build" },
					],
					value: "",
					required: true,
				},
			],
		});
		assertCurrent();
		const details: PlanApprovalDetails = { planFilePath, title: plan.title, planExists: true };
		if (result.kind !== "submit" || result.answers.decision !== "approve") {
			if (state.planFilePath !== planFilePath) {
				const refined = { ...state, planFilePath };
				this.#recordPlan(refined);
				this.session.setPlanModeState(refined);
			}
			return { details, content: [{ type: "text", text: "Plan not approved. Stay in Plan mode and revise it." }] };
		}
		const currentContent = await readPlanFile(planFilePath, fileOptions);
		assertCurrent();
		if (currentContent !== planContent) {
			throw new ToolError(
				"The plan changed while it was open. Propose it again so the new version can be reviewed.",
			);
		}
		manager.appendModeChange("none", { approvedPlanFilePath: planFilePath });
		this.session.setPlanReferencePath(planFilePath);
		this.#leave();
		this.onChange();
		let text = "Plan approved. Build mode is active.";
		try {
			await autosaveApprovedPlan({
				settings: this.session.settings,
				cwd: fileOptions.cwd,
				title: plan.title,
				planContent,
			});
		} catch (error) {
			logger.warn("Desktop could not autosave approved plan", { error });
			text += " Could not autosave the plan to the project.";
		}
		return { details, content: [{ type: "text", text }] };
	}
}
