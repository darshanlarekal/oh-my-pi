import * as path from "node:path";
import { getAgentDir, resolveEquivalentPath, TempDir } from "@oh-my-pi/pi-utils";
import { AUTOMATIONS_WORKER_ARG } from "../cli/worker-selectors";
import { daemonClient } from "../daemon/client";
import { AUTOMATIONS_MODULE, AUTOMATIONS_MODULE_VERSION, type DaemonClient, GLOBAL_SCOPE } from "../daemon/protocol";
import { resolveCliEntryCmd, SMOKE_TEST_TIMEOUT_MS, workerEnvFromParent } from "../subprocess/worker-client";
import { AutomationStore } from "./automation-store";

/** Find or start the profile's persistent unit over the existing local OMP daemon connection. */
export async function ensureAutomationService(signal?: AbortSignal): Promise<void> {
	const daemon = await daemonClient();
	if (daemon.welcome.caps[AUTOMATIONS_MODULE] !== AUTOMATIONS_MODULE_VERSION) {
		throw new Error("This OMP daemon does not support desktop automations. Restart it with the current OMP build.");
	}
	const timeout = AbortSignal.timeout(10_000);
	await openAutomationUnit(
		daemon,
		path.resolve(getAgentDir()),
		workerEnvFromParent(),
		signal ? AbortSignal.any([signal, timeout]) : timeout,
	);
}

async function openAutomationUnit(
	daemon: DaemonClient,
	agentDir: string,
	env: Record<string, string>,
	signal: AbortSignal,
) {
	const [application, ...entry] = resolveCliEntryCmd();
	return daemon.open(
		{
			kind: AUTOMATIONS_MODULE,
			scope: GLOBAL_SCOPE,
			key: resolveEquivalentPath(agentDir),
			lease: false,
			params: { application, args: [...entry, AUTOMATIONS_WORKER_ARG], cwd: agentDir, env },
		},
		signal,
	);
}

/** Distribution smoke: a due job must reach the closed-chat path and safely reject a vanished project. */
export async function smokeTestAutomationService(): Promise<void> {
	await using dir = await TempDir.create("@omp-automations-smoke-");
	const env = workerEnvFromParent({ PI_CODING_AGENT_DIR: dir.path() });
	delete env.OMP_PROFILE;
	delete env.PI_PROFILE;
	using store = new AutomationStore(dir.join("automations", "schedules.db"));
	const missing = dir.join("missing");
	const id = store.add(
		{ file: dir.join("missing.jsonl"), cwd: missing, session_id: "smoke", title: "Smoke" },
		"Smoke",
		Date.now(),
		null,
	);
	const daemon = await daemonClient();
	const signal = AbortSignal.timeout(SMOKE_TEST_TIMEOUT_MS);
	const { unit } = await openAutomationUnit(daemon, dir.path(), env, signal);
	try {
		while (true) {
			const job = store.get(id);
			if (job?.paused && job.detail.startsWith("The project folder moved or is unavailable")) break;
			if (signal.aborted || job?.status === "blocked")
				throw new Error(`Automation smoke failed: ${job?.detail || "job not processed"}`);
			await Bun.sleep(25);
		}
	} finally {
		await daemon.request({ op: "stop", unit: unit.id, timeoutMs: 2_000 });
	}
}
