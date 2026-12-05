/**
 * The desktop terminal's worker half: one interactive shell on a real PTY,
 * started only when the user opens the terminal, anchored to the active
 * project, and interpreted by the headless terminal the transcript already
 * uses. The native pane draws only sanitized rows; keys and pastes go back to
 * the PTY as the bytes a terminal sends. No shell text is ever built here.
 */
import * as path from "node:path";
import { PtySession, type PtyArgvStartOptions, type PtyRunResult } from "@oh-my-pi/pi-natives";
import { sanitizeText } from "@oh-my-pi/pi-utils";
import { TerminalQueryResponder } from "@oh-my-pi/pi-utils/vterm";
import { Settings } from "../../config/settings";
import { PtyReplay } from "../../ui/transcript/pty-replay";
import type { DesktopAction, DesktopTerminal } from "./binding";

const DEFAULT_COLS = 80;
const DEFAULT_ROWS = 24;
const MIN_COLS = 20;
const MAX_COLS = 400;
const MIN_ROWS = 4;
const MAX_ROWS = 300;
/** Rows a publication carries; older scrollback is dropped. */
const MAX_PUBLISH_ROWS = 600;
/** Output coalescing while a shell streams; keeps N-API snapshots bounded. */
const PUBLISH_MS = 33;
/** Chunks buffered before the replay catches up; a drop resynchronizes the parser. */
const MAX_CHUNKS = 512;
const MAX_INPUT_CHARS = 1 << 20;

export interface ShellLaunch {
	application: string;
	args: string[];
	env: Record<string, string>;
}

export interface DesktopTerminalSession {
	startArgv(
		options: PtyArgvStartOptions,
		onChunk?: ((error: Error | null, chunk: string) => void) | undefined | null,
		onStart?: ((error: Error | null, pid: number) => void) | undefined | null,
	): Promise<PtyRunResult>;
	write(data: string): void;
	resize(cols: number, rows: number): void;
	kill(): void;
}

/** Test seams only; the desktop host constructs the controller with the publisher. */
export interface DesktopTerminalOptions {
	createSession?: () => DesktopTerminalSession | Promise<DesktopTerminalSession>;
	resolveShell?: (cwd: string) => Promise<ShellLaunch>;
	publishIntervalMs?: number;
}

interface LiveTerminal {
	id: string;
	cwd: string;
	replay: PtyReplay;
	responder: TerminalQueryResponder;
	cols: number;
	rows: number;
	state: "starting" | "running" | "exited" | "error";
	status: string;
	shellName: string;
	session: DesktopTerminalSession | undefined;
	started: boolean;
	finished: boolean;
	pendingInput: string;
	chunks: string[];
	draining: boolean;
}

/** The interactive args for the centrally resolved shell. */
export function interactiveShellArgs(shell: string): string[] {
	const name = shell.replace(/\\/g, "/").split("/").pop()?.toLowerCase() ?? "";
	if (name === "cmd" || name === "cmd.exe") return [];
	if (name === "powershell" || name === "powershell.exe" || name === "pwsh" || name === "pwsh.exe") {
		return ["-NoLogo"];
	}
	return ["-i"];
}

/**
 * The environment for a shell with a user at its terminal: the central shell
 * environment minus the unattended-command guards, with color kept.
 */
export function interactiveShellEnv(base: Record<string, string>, shell: string): Record<string, string> {
	const env: Record<string, string> = {
		...base,
		SHELL: shell,
		TERM: !base.TERM || base.TERM === "dumb" ? "xterm-256color" : base.TERM,
	};
	if (!env.COLORTERM) env.COLORTERM = "truecolor";
	delete env.CI;
	delete env.NO_COLOR;
	delete env.GPG_TTY;
	delete env.GIT_EDITOR;
	delete env.PWD;
	delete env.OLDPWD;
	return env;
}

export async function defaultShell(): Promise<ShellLaunch> {
	const settings = await Settings.init();
	const config = settings.getShellConfig();
	const shell = config.shell;
	return {
		application: shell,
		args: interactiveShellArgs(shell),
		env: interactiveShellEnv(config.env, shell),
	};
}

function defaultSession(): DesktopTerminalSession {
	return new PtySession();
}

function errorText(error: unknown): string {
	return error instanceof Error ? error.message : String(error);
}

function clamp(value: number, min: number, max: number): number {
	if (!Number.isFinite(value)) return min;
	return Math.min(max, Math.max(min, Math.trunc(value)));
}

/**
 * One terminal per active project. Native sends the terminal id it minted;
 * publications echo it, so stale output and keys from a replaced shell are
 * ignored on both sides.
 */
export class DesktopTerminalController {
	readonly #publish: (state: DesktopTerminal) => void;
	readonly #createSession: () => DesktopTerminalSession | Promise<DesktopTerminalSession>;
	readonly #resolveShell: (cwd: string) => Promise<ShellLaunch>;
	readonly #publishIntervalMs: number;
	#live: LiveTerminal | undefined;
	#publishTimer: ReturnType<typeof setTimeout> | undefined;

	constructor(publish: (state: DesktopTerminal) => void, options: DesktopTerminalOptions = {}) {
		this.#publish = publish;
		this.#createSession = options.createSession ?? defaultSession;
		this.#resolveShell = options.resolveShell ?? defaultShell;
		this.#publishIntervalMs = Math.max(0, options.publishIntervalMs ?? PUBLISH_MS);
	}

	/** Apply one native terminal gesture. Resolves once an open has been launched. */
	async handle(cwd: string, action: DesktopAction): Promise<void> {
		switch (action.kind) {
			case "terminal-open":
			case "terminal-new": {
				const id = action.value;
				if (!id || !cwd) return;
				if (this.#live?.id === id && action.kind === "terminal-open") return;
				await this.#open(cwd, id);
				return;
			}
			case "terminal-input": {
				const live = this.#matching(action.value);
				if (!live || live.finished) return;
				const data = action.answers.input;
				if (data) this.#input(live, data);
				return;
			}
			case "terminal-resize": {
				const live = this.#matching(action.value);
				if (!live || live.finished) return;
				const cols = Number(action.answers.cols);
				const rows = Number(action.answers.rows);
				if (!Number.isFinite(cols) || !Number.isFinite(rows)) return;
				this.#resize(live, clamp(cols, MIN_COLS, MAX_COLS), clamp(rows, MIN_ROWS, MAX_ROWS));
				return;
			}
			case "terminal-close": {
				const live = this.#matching(action.value);
				if (live) this.#stop(live, true);
				return;
			}
			default:
				return;
		}
	}

	/** End the shell and release its PTY, screen and publish timer. Safe to call twice. */
	close(): void {
		const live = this.#live;
		if (!live) {
			if (this.#publishTimer !== undefined) {
				clearTimeout(this.#publishTimer);
				this.#publishTimer = undefined;
			}
			return;
		}
		this.#stop(live, true);
	}

	#matching(id: string): LiveTerminal | undefined {
		const live = this.#live;
		if (!live || !id || id !== live.id) return undefined;
		return live;
	}

	async #open(cwd: string, id: string): Promise<void> {
		const previous = this.#live;
		if (previous) this.#stop(previous, false);
		const live: LiveTerminal = {
			id,
			cwd,
			replay: new PtyReplay({ cols: DEFAULT_COLS, rows: DEFAULT_ROWS }),
			responder: new TerminalQueryResponder({ hostCursorHandshake: process.platform === "win32" }),
			cols: DEFAULT_COLS,
			rows: DEFAULT_ROWS,
			state: "starting",
			status: "Starting shell…",
			shellName: "",
			session: undefined,
			started: false,
			finished: false,
			pendingInput: "",
			chunks: [],
			draining: false,
		};
		this.#live = live;
		this.#publishState(live);
		try {
			const launch = await this.#resolveShell(cwd);
			if (this.#live !== live) return;
			live.shellName = path.basename(launch.application) || launch.application;
			live.status = `Starting ${live.shellName}…`;
			this.#publishState(live);
			const session = await this.#createSession();
			if (this.#live !== live) {
				try {
					session.kill();
				} catch {
					// The launch was superseded before it started.
				}
				return;
			}
			live.session = session;
			const options = {
				application: launch.application,
				args: launch.args,
				cwd,
				env: launch.env,
				cols: live.cols,
				rows: live.rows,
			};
			let run: Promise<PtyRunResult>;
			try {
				run = session.startArgv(
					options,
					(error, chunk) => {
						if (error) this.#fail(live, error);
						else if (chunk) this.#chunk(live, chunk);
					},
					error => {
						if (error) this.#fail(live, error);
						else this.#started(live);
					},
				);
			} catch (error) {
				this.#fail(live, error);
				return;
			}
			void run.then(
				result => this.#exit(live, result),
				error => this.#fail(live, error),
			);
		} catch (error) {
			this.#fail(live, error);
		}
	}

	#started(live: LiveTerminal): void {
		if (this.#live !== live || live.finished || live.started) return;
		live.started = true;
		live.state = "running";
		live.status = `${live.shellName} · ${live.cols}×${live.rows}`;
		if (live.pendingInput) {
			const data = live.pendingInput;
			live.pendingInput = "";
			this.#write(live, data);
		}
		this.#schedule(live);
	}

	#input(live: LiveTerminal, data: string): void {
		if (this.#live !== live || live.finished) return;
		const bounded = data.length > MAX_INPUT_CHARS ? data.slice(0, MAX_INPUT_CHARS) : data;
		if (!live.started || !live.session) {
			const room = MAX_INPUT_CHARS - live.pendingInput.length;
			if (room > 0) live.pendingInput += bounded.slice(0, room);
			return;
		}
		this.#write(live, bounded);
	}

	#write(live: LiveTerminal, data: string): void {
		try {
			live.session?.write(data);
		} catch {
			// A shell that exited between the key and the write has nothing to read it.
		}
	}

	#chunk(live: LiveTerminal, chunk: string): void {
		if (this.#live !== live || live.finished) return;
		const reply = live.responder.feed(chunk);
		if (reply) this.#input(live, reply);
		live.chunks.push(chunk);
		const overflow = live.chunks.length - MAX_CHUNKS;
		if (overflow > 0) {
			live.chunks.splice(0, overflow);
			// A dropped chunk can split an escape string; a stray ST resynchronizes
			// the parser when the terminator itself was in the dropped bytes.
			live.chunks[0] = `\x1b\\${live.chunks[0]}`;
		}
		void this.#drain(live);
	}

	async #drain(live: LiveTerminal): Promise<void> {
		if (live.draining) return;
		live.draining = true;
		try {
			while (live.chunks.length > 0 && this.#live === live) {
				const chunk = live.chunks.shift()!;
				try {
					await live.replay.write(chunk);
				} catch (error) {
					this.#fail(live, error);
					return;
				}
				this.#schedule(live);
			}
		} finally {
			live.draining = false;
			if (live.chunks.length > 0 && this.#live === live) void this.#drain(live);
		}
	}

	#resize(live: LiveTerminal, cols: number, rows: number): void {
		if (cols === live.cols && rows === live.rows) return;
		live.cols = cols;
		live.rows = rows;
		live.replay.resize(cols, rows);
		if (live.session) {
			try {
				live.session.resize(cols, rows);
			} catch {
				// The shell may already have exited.
			}
		}
		if (live.state === "running") live.status = `${live.shellName} · ${cols}×${rows}`;
		this.#schedule(live);
	}

	#exit(live: LiveTerminal, result: PtyRunResult): void {
		if (this.#live !== live || live.finished) return;
		live.finished = true;
		live.pendingInput = "";
		live.state = "exited";
		live.status = result.timedOut
			? "Timed out"
			: result.cancelled
				? "Ended"
				: result.exitCode === undefined
					? "Exited"
					: `Exit ${result.exitCode}`;
		this.#schedule(live);
	}

	#fail(live: LiveTerminal, error: unknown): void {
		if (this.#live !== live || live.finished) return;
		live.finished = true;
		live.pendingInput = "";
		live.chunks.length = 0;
		live.state = "error";
		live.status = sanitizeText(errorText(error)).slice(0, 200) || "Shell failed to start.";
		try {
			live.session?.kill();
		} catch {
			// Nothing running to stop.
		}
		this.#schedule(live);
	}

	#stop(live: LiveTerminal, publishClosed: boolean): void {
		if (this.#live === live) this.#live = undefined;
		if (this.#publishTimer !== undefined) {
			clearTimeout(this.#publishTimer);
			this.#publishTimer = undefined;
		}
		live.finished = true;
		live.pendingInput = "";
		live.chunks.length = 0;
		try {
			live.session?.kill();
		} catch {
			// Already gone.
		}
		live.replay.dispose();
		if (publishClosed) {
			this.#emit({ id: live.id, state: "closed", lines: [], status: "Closed." });
		}
	}

	#schedule(live: LiveTerminal): void {
		if (this.#live !== live) return;
		if (this.#publishIntervalMs === 0) {
			this.#publishState(live);
			return;
		}
		if (this.#publishTimer !== undefined) return;
		this.#publishTimer = setTimeout(() => {
			this.#publishTimer = undefined;
			if (this.#live === live) this.#publishState(live);
		}, this.#publishIntervalMs);
	}

	#publishState(live: LiveTerminal): void {
		const rows = live.replay.rows(true);
		const start = Math.max(0, rows.length - MAX_PUBLISH_ROWS);
		const lines: string[] = [];
		for (let index = start; index < rows.length; index++) {
			lines.push(sanitizeText(rows[index]!));
		}
		this.#emit({ id: live.id, state: live.state, lines, status: live.status });
	}

	#emit(state: DesktopTerminal): void {
		try {
			this.#publish(state);
		} catch {
			// A closing window no longer accepts terminal snapshots.
		}
	}
}
