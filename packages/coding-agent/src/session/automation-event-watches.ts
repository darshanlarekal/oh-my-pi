import { errorMessage, getAgentDir, logger } from "@oh-my-pi/pi-utils";
import { discoverSessionAuthStorage } from "./auth-broker-config";
import type { AuthStorage } from "./auth-storage";
import { watchAutomationEvent } from "./automation-events";
import type { AutomationRecord, AutomationStore } from "./automation-store";

interface Watch {
	revision: number;
	controller: AbortController;
	pending?: Promise<void>;
	retryAt: number;
	failures: number;
}

/** The profile's existing runner owns subscriptions even when no chat worker exists. */
export class AutomationEventWatches {
	readonly #watches = new Map<string, Watch>();
	readonly #pending = new Set<Promise<void>>();
	#auth: Promise<AuthStorage> | undefined;

	constructor(readonly store: AutomationStore) {}

	advance(now: number): void {
		const jobs = this.store.eventWatches();
		const revisions = new Map(jobs.map(job => [job.id, job.event_revision]));
		for (const [id, watch] of this.#watches) {
			if (revisions.get(id) !== watch.revision) {
				watch.controller.abort();
				this.#watches.delete(id);
			}
		}
		for (const job of jobs) {
			let watch = this.#watches.get(job.id);
			if (!watch) {
				watch = { revision: job.event_revision, controller: new AbortController(), retryAt: 0, failures: 0 };
				this.#watches.set(job.id, watch);
			}
			if (watch.pending || now < watch.retryAt) continue;
			const current = watch;
			const pending = this.#run(job, watch)
				.catch(error => {
					logger.warn("Could not record MCP automation connection state", { error: errorMessage(error) });
				})
				.finally(() => {
					current.pending = undefined;
					this.#pending.delete(pending);
				});
			watch.pending = pending;
			this.#pending.add(pending);
		}
	}

	async close(): Promise<void> {
		for (const watch of this.#watches.values()) watch.controller.abort();
		await Promise.allSettled(this.#pending);
		const auth = await this.#auth?.catch(() => undefined);
		auth?.close();
	}

	async #run(job: AutomationRecord, watch: Watch): Promise<void> {
		const { signal } = watch.controller;
		const started = Date.now();
		try {
			if (watch.failures === 0) this.store.eventStatus(job, "connecting", "");
			const agentDir = getAgentDir();
			const auth = await (this.#auth ??= discoverSessionAuthStorage(agentDir, { cwd: agentDir }).catch(error => {
				this.#auth = undefined;
				throw error;
			}));
			if (signal.aborted) return;
			await auth.credentials.reload();
			await watchAutomationEvent(this.store, job, auth, signal);
			watch.failures = 0;
			watch.retryAt = Date.now();
		} catch (error) {
			if (signal.aborted) return;
			// Back off on repeated immediate failures; a stream that ran for a while already waited.
			watch.failures = Date.now() - started >= 60_000 ? 1 : Math.min(6, watch.failures + 1);
			watch.retryAt = Date.now() + 1_000 * 2 ** (watch.failures - 1) + Math.random() * 750;
			this.store.eventStatus(
				job,
				"reconnecting",
				this.#auth ? errorMessage(error) : "Could not read this profile's credentials. Retrying.",
			);
		}
	}
}
