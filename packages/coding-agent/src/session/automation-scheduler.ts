import { errorMessage, logger } from "@oh-my-pi/pi-utils";
import { AUTOMATIONS_WORKER_ARG } from "../cli/worker-selectors";
import { resolveCliEntryCmd } from "../subprocess/worker-client";
import { AutomationEventWatches } from "./automation-event-watches";
import { AUTOMATION_POLL_MS, AutomationStore } from "./automation-store";
import { FileSessionStorage } from "./session-storage";

const MAX_RUNS = 2;
const IDLE_GRACE_MS = 30_000;

/** One scheduler per profile. The daemon owns stdin and keeps the service alive without any window. */
export async function runAutomationService(): Promise<void> {
	using store = AutomationStore.openExisting();
	if (!store) throw new Error("This profile has no automation store.");
	const events = new AutomationEventWatches(store);
	const storage = new FileSessionStorage();
	const entry = resolveCliEntryCmd();
	const active = new Map<string, Bun.Subprocess>();
	const stdin = Bun.stdin.stream().getReader();
	const stop = new AbortController();
	void stdin.read().then(
		() => stop.abort(),
		() => stop.abort(),
	);
	process.stdout.write("ready\n");
	let idleSince: number | undefined;
	try {
		while (!stop.signal.aborted) {
			const now = Date.now();
			try {
				store.recoverInterrupted();
				events.advance(now);
				if (active.size === 0 && !store.hasWork()) {
					idleSince ??= now;
					if (now - idleSince >= IDLE_GRACE_MS) return;
				} else {
					idleSince = undefined;
					if (active.size < MAX_RUNS) {
						for (const job of store.due(now)) {
							if (active.has(job.session_id) || storage.isSessionOwnedElsewhere(job.file)) continue;
							const child = Bun.spawn([...entry, AUTOMATIONS_WORKER_ARG, job.id], {
								stdin: "ignore",
								stdout: "ignore",
								stderr: "ignore",
							});
							active.set(job.session_id, child);
							void child.exited.then(code => {
								active.delete(job.session_id);
								if (code !== 0 && !stop.signal.aborted) {
									logger.warn("Automation subprocess exited", { id: job.id, code });
									try {
										store.blockTarget(
											job,
											"The background worker could not start. Resume the automation to try again.",
										);
									} catch (error) {
										logger.warn("Could not save automation failure", {
											id: job.id,
											error: errorMessage(error),
										});
									}
								}
							});
							if (active.size >= MAX_RUNS) break;
						}
					}
				}
			} catch (error) {
				logger.warn("Automation scheduler could not check due work", { error: errorMessage(error) });
			}
			await Bun.sleep(AUTOMATION_POLL_MS);
		}
	} finally {
		const closed = events.close();
		for (const child of active.values()) child.kill();
		await Promise.allSettled([...active.values()].map(child => child.exited));
		await closed;
		await stdin.cancel();
	}
}
