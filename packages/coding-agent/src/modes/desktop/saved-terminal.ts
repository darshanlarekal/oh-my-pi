import { errorMessage, getAgentDir, resolveEquivalentPath, sanitizeText } from "@oh-my-pi/pi-utils";
import { daemonClient } from "../../daemon/client";
import {
	type DaemonClient,
	type DaemonPtyScreen,
	DESKTOP_PTY_CAP,
	type UnitScope,
	type UnitSnapshot,
} from "../../daemon/protocol";
import type { DesktopAction, DesktopTerminal } from "./binding";
import { defaultShell } from "./terminal";

const KEY_PREFIX = "shell-";
const MAX_SHELLS = 8;
const MAX_INPUT = 1 << 20;

interface View {
	id: string;
	scope: UnitScope;
	selected?: UnitSnapshot;
	units: UnitSnapshot[];
	screen?: DaemonPtyScreen;
	cols: number;
	rows: number;
	input: string;
	discard?: boolean;
	abort?: AbortController;
	off?: () => void;
}

function gridSize(value: string | undefined, min: number, max: number, fallback: number): number {
	const size = Number(value);
	return Number.isInteger(size) ? Math.max(min, Math.min(max, size)) : fallback;
}

function matches(unit: UnitSnapshot, scope: UnitScope): boolean {
	return (
		unit.kind === "proc" &&
		unit.scope.kind === "session" &&
		scope.kind === "session" &&
		unit.scope.id === scope.id &&
		unit.key.startsWith(KEY_PREFIX)
	);
}

function ended(unit: UnitSnapshot): boolean {
	return unit.state === "exited" || unit.state === "failed";
}

/** The chat worker owns a view, not the PTY. The daemon can keep the shell without this worker. */
export class SavedDesktopTerminal {
	#view?: View;
	#suspended = false;

	constructor(
		readonly publish: (state: DesktopTerminal) => void,
		readonly sessionId: () => string,
		readonly saveChat: () => Promise<void>,
	) {}

	close(): void {
		const view = this.#view;
		this.#view = undefined;
		if (view) this.#disconnect(view);
	}

	async handle(cwd: string, action: DesktopAction): Promise<void> {
		if (action.kind === "terminal-suspend" || action.kind === "terminal-resume") {
			this.#suspended = action.kind === "terminal-suspend";
			const view = this.#view;
			if (view) {
				if (this.#suspended) this.#disconnect(view);
				else if (view.selected && !view.abort) this.#watch(view, await daemonClient());
			}
			return;
		}
		const { value: id, answers } = action;
		if (!id || !cwd) return;
		let view = this.#view;
		try {
			switch (action.kind) {
				case "terminal-open":
				case "terminal-new":
				case "terminal-select": {
					this.close();
					const sessionId = this.sessionId();
					const identity = new Bun.CryptoHasher("sha256")
						.update(resolveEquivalentPath(getAgentDir()))
						.update("\0")
						.update(sessionId)
						.update("\0")
						.update(resolveEquivalentPath(cwd))
						.digest("hex");
					view = { id, scope: { kind: "session", id: identity }, units: [], cols: 80, rows: 24, input: "" };
					this.#view = view;
					this.#setGrid(view, answers);
					await this.#open(view, cwd, sessionId, action);
					return;
				}
				case "terminal-hide":
					if (view?.id === id) this.close();
					return;
			}
			if (!view || view.id !== id) return;
			if (action.kind === "terminal-resize") this.#setGrid(view, answers);
			const selected = view.selected;
			if (!selected) {
				if (action.kind === "terminal-close") {
					view.discard = true;
					this.#emit(view, "closed");
					this.close();
					return;
				}
				if (action.kind === "terminal-input" && answers.input) {
					view.input += answers.input.slice(0, MAX_INPUT - view.input.length);
				}
				return;
			}
			const client = await daemonClient();
			if (this.#view !== view || view.selected?.id !== selected.id) return;
			const unit = selected.id;
			switch (action.kind) {
				case "terminal-input":
					if (!ended(selected) && answers.input) {
						await client.request({ op: "send", unit, data: answers.input.slice(0, MAX_INPUT) });
					}
					break;
				case "terminal-resize":
					if (!ended(selected)) await this.#resize(view, client, unit);
					break;
				case "terminal-rename":
					await client.request({ op: "pty-change", unit, change: "rename", label: answers.label ?? "" });
					break;
				case "terminal-close": {
					this.#disconnect(view);
					await client.request({ op: "pty-change", unit, change: "close" });
					if (this.#view !== view) return;
					view.units = await this.#list(view, client);
					view.screen = undefined;
					view.selected = view.units[0];
					if (view.selected) this.#watch(view, client);
					else {
						this.#emit(view, "closed");
						this.close();
					}
					break;
				}
			}
		} catch (error) {
			if (view && this.#view === view) this.#emit(view, "error", errorMessage(error));
		}
	}

	#setGrid(view: View, answers: DesktopAction["answers"]): void {
		view.cols = gridSize(answers.cols, 20, 400, view.cols);
		view.rows = gridSize(answers.rows, 4, 300, view.rows);
	}

	async #list(view: View, client: DaemonClient): Promise<UnitSnapshot[]> {
		const { units } = await client.request({ op: "list", scope: view.scope, kind: "proc" });
		return units.filter(unit => matches(unit, view.scope)).sort((a, b) => a.createdAt - b.createdAt);
	}

	async #open(view: View, cwd: string, sessionId: string, action: DesktopAction): Promise<void> {
		const client = await daemonClient();
		if (!client.welcome.caps[DESKTOP_PTY_CAP]) throw new Error("Restart the OMP daemon to use saved terminals.");
		view.units = await this.#list(view, client);
		if (this.#view !== view) return;
		view.selected =
			action.kind === "terminal-new"
				? undefined
				: (view.units.find(unit => unit.id === action.answers.shell) ??
					view.units.find(unit => !ended(unit)) ??
					view.units.at(-1));
		if (!view.selected) {
			if (view.units.length >= MAX_SHELLS)
				throw new Error(`Close a terminal before opening more than ${MAX_SHELLS}.`);
			if (action.kind === "terminal-select") throw new Error("That terminal was closed.");
			const launch = await defaultShell();
			if (this.#view !== view || this.sessionId() !== sessionId) return;
			await this.saveChat();
			if (this.#view !== view || this.sessionId() !== sessionId) return;
			let index = 1;
			while (view.units.some(unit => unit.label === `Terminal ${index}`)) index++;
			const { unit } = await client.open({
				kind: "proc",
				scope: view.scope,
				key: `${KEY_PREFIX}${crypto.randomUUID()}`,
				label: `Terminal ${index}`,
				proc: { ...launch, cwd, pty: true, terminal: { cols: view.cols, rows: view.rows } },
				policy: { hold: "persist", survive: "exec", restart: "no" },
				lease: false,
			});
			if (view.discard) {
				await client.request({ op: "pty-change", unit: unit.id, change: "close" });
				return;
			}
			if (this.#view !== view) return;
			view.units.push(unit);
			view.selected = unit;
		} else if (!ended(view.selected)) {
			await this.#resize(view, client, view.selected.id);
		}
		if (this.#view !== view) return;
		const data = view.input;
		view.input = "";
		if (data && !ended(view.selected)) await client.request({ op: "send", unit: view.selected.id, data });
		this.#watch(view, client);
	}

	#resize(view: View, client: DaemonClient, unit: string): Promise<unknown> {
		return client.request({ op: "pty-change", change: "resize", unit, cols: view.cols, rows: view.rows });
	}

	#disconnect(view: View): void {
		view.abort?.abort();
		view.abort = undefined;
		view.off?.();
		view.off = undefined;
	}

	#watch(view: View, client: DaemonClient): void {
		if (this.#view !== view || this.#suspended || view.abort) return;
		const controller = (view.abort = new AbortController());
		const current = () => this.#view === view && !controller.signal.aborted;
		const refresh = async () => {
			const units = await this.#list(view, client);
			if (!current()) return;
			view.units = units;
			const selected = units.find(unit => unit.id === view.selected?.id);
			if (!selected) {
				this.#disconnect(view);
				view.screen = undefined;
				view.selected = units[0];
				if (view.selected) this.#watch(view, client);
				else {
					this.#emit(view, "closed");
					this.close();
				}
			} else {
				view.selected = selected;
				if (view.screen) this.#emit(view);
			}
		};
		const report = (error: unknown) => {
			if (current()) this.#emit(view, "error", errorMessage(error));
		};
		const offUnit = client.onUnit(event => {
			if (matches(event.unit, view.scope)) void refresh().catch(report);
		});
		const offReconnect = client.onReconnect(() => {
			if (!current()) return;
			void refresh().then(() => {
				if (!current()) return;
				this.#disconnect(view);
				this.#watch(view, client);
			}, report);
		});
		view.off = () => {
			offUnit();
			offReconnect();
		};
		void (async () => {
			const unit = view.selected!.id;
			let cursor: string | undefined;
			while (current()) {
				const result = await client.request({ op: "pty-screen", unit, cursor }, controller.signal);
				if (!current()) return;
				cursor = result.cursor;
				if (result.screen) {
					view.selected = result.unit;
					view.screen = result.screen;
					this.#emit(view);
				}
				if (ended(result.unit)) return;
				if (result.screen) await Bun.sleep(33);
			}
		})().catch(report);
	}

	#emit(view: View, state?: string, detail?: string): void {
		const unit = view.selected;
		this.publish({
			id: view.id,
			state: state ?? (unit?.state === "failed" ? "error" : unit?.state === "exited" ? "exited" : "running"),
			status: sanitizeText(
				detail ?? unit?.exitReason ?? (unit?.exitCode === undefined ? "" : `Exit ${unit.exitCode}`),
			),
			...view.screen,
			lines: view.screen?.lines ?? [],
			selected: unit?.id,
			shells: view.units.map(item => ({ id: item.id, label: item.label })),
		});
	}
}
