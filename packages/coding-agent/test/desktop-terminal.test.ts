import { describe, expect, it } from "bun:test";
import { type PtyArgvStartOptions, type PtyRunResult } from "@oh-my-pi/pi-natives";
import type { DesktopTerminal } from "../src/modes/desktop/binding";
import {
	DesktopTerminalController,
	type DesktopTerminalSession,
	interactiveShellArgs,
	interactiveShellEnv,
} from "../src/modes/desktop/terminal";

class FakeSession implements DesktopTerminalSession {
	writes: string[] = [];
	resizes: [number, number][] = [];
	killed = false;
	options: PtyArgvStartOptions | undefined;
	#onChunk: ((error: Error | null, chunk: string) => void) | null | undefined;
	#pending = Promise.withResolvers<PtyRunResult>();

	startArgv(
		options: PtyArgvStartOptions,
		onChunk?: ((error: Error | null, chunk: string) => void) | undefined | null,
		onStart?: ((error: Error | null, pid: number) => void) | undefined | null,
	): Promise<PtyRunResult> {
		this.options = options;
		this.#onChunk = onChunk;
		onStart?.(null, 101);
		return this.#pending.promise;
	}

	write(data: string): void {
		this.writes.push(data);
	}

	resize(cols: number, rows: number): void {
		this.resizes.push([cols, rows]);
	}

	kill(): void {
		this.killed = true;
		this.#pending.resolve({ cancelled: true, timedOut: false });
	}

	feed(chunk: string): void {
		this.#onChunk?.(null, chunk);
	}
}

interface Harness {
	controller: DesktopTerminalController;
	states: DesktopTerminal[];
	sessions: FakeSession[];
	nextPublish(): Promise<void>;
}

function harness(): Harness {
	const states: DesktopTerminal[] = [];
	const sessions: FakeSession[] = [];
	const waiters: Array<() => void> = [];
	const controller = new DesktopTerminalController(
		state => {
			states.push(state);
			for (const resolve of waiters.splice(0)) resolve();
		},
		{
			publishIntervalMs: 0,
			resolveShell: async () => ({ application: "/bin/bash", args: ["-i"], env: { TERM: "xterm-256color" } }),
			createSession: () => {
				const session = new FakeSession();
				sessions.push(session);
				return session;
			},
		},
	);
	const nextPublish = (): Promise<void> => {
		const { promise, resolve } = Promise.withResolvers<void>();
		waiters.push(resolve);
		return promise;
	};
	return { controller, states, sessions, nextPublish };
}

/** Waits for the output's own publish, not a guessed delay. */
async function waitFor(predicate: () => boolean, nextPublish: () => Promise<void>): Promise<void> {
	while (!predicate()) await nextPublish();
}

describe("DesktopTerminalController", () => {
	it("does nothing until an explicit open starts the user's shell at the project cwd", async () => {
		const { controller, states, sessions } = harness();
		expect(states).toHaveLength(0);
		expect(sessions).toHaveLength(0);

		await controller.handle("/work/omp", { kind: "terminal-open", value: "terminal-7", answers: {} });

		expect(sessions).toHaveLength(1);
		expect(sessions[0]!.options?.application).toBe("/bin/bash");
		expect(sessions[0]!.options?.args).toEqual(["-i"]);
		expect(sessions[0]!.options?.cwd).toBe("/work/omp");
		expect(states.at(-1)).toMatchObject({ id: "terminal-7", state: "running" });
		controller.close();
	});

	it("ignores empty ids and an empty cwd instead of reaching a shell", async () => {
		const { controller, sessions } = harness();
		await controller.handle("/work/omp", { kind: "terminal-open", value: "", answers: {} });
		await controller.handle("", { kind: "terminal-open", value: "terminal-empty-cwd", answers: {} });
		expect(sessions).toHaveLength(0);

		await controller.handle("/work/omp", { kind: "terminal-open", value: "terminal-8", answers: {} });
		const session = sessions[0]!;
		await controller.handle("/work/omp", { kind: "terminal-input", value: "", answers: { input: "wrong" } });
		await controller.handle("/work/omp", { kind: "terminal-close", value: "", answers: {} });
		expect(session.writes).toEqual([]);
		expect(session.killed).toBe(false);
		controller.close();
	});

	it("scopes input, resize and close to the current id", async () => {
		const { controller, sessions } = harness();
		await controller.handle("/work/omp", { kind: "terminal-open", value: "terminal-1", answers: {} });
		const session = sessions[0]!;

		await controller.handle("/work/omp", {
			kind: "terminal-input",
			value: "terminal-0",
			answers: { input: "stale\r" },
		});
		await controller.handle("/work/omp", {
			kind: "terminal-input",
			value: "terminal-1",
			answers: { input: "pwd\r" },
		});
		expect(session.writes).toEqual(["pwd\r"]);

		await controller.handle("/work/omp", {
			kind: "terminal-resize",
			value: "terminal-1",
			answers: { cols: "120", rows: "40" },
		});
		expect(session.resizes).toEqual([[120, 40]]);

		await controller.handle("/work/omp", { kind: "terminal-close", value: "terminal-0", answers: {} });
		expect(session.killed).toBe(false);
		await controller.handle("/work/omp", { kind: "terminal-close", value: "terminal-1", answers: {} });
		expect(session.killed).toBe(true);
		controller.close();
	});

	it("renders real PTY output as plain bounded rows", async () => {
		const { controller, states, sessions, nextPublish } = harness();
		await controller.handle("/work/omp", { kind: "terminal-open", value: "terminal-2", answers: {} });
		const session = sessions[0]!;

		session.feed("\x1b[31mhello\x1b[0m\r\n");
		await waitFor(() => states.some(state => state.lines.some(line => line === "hello")), nextPublish);
		const rendered = states.flatMap(state => state.lines);
		expect(rendered.some(line => line.includes("hello"))).toBe(true);
		expect(rendered.some(line => line.includes("\x1b"))).toBe(false);

		session.feed("row\r\n".repeat(650));
		await waitFor(() => states.some(state => state.lines.length === 600), nextPublish);
		for (const state of states) expect(state.lines.length).toBeLessThanOrEqual(600);
		controller.close();
	});

	it("ends the old shell before starting one under another project", async () => {
		const { controller, states, sessions } = harness();
		await controller.handle("/work/omp", { kind: "terminal-open", value: "terminal-3", answers: {} });
		const first = sessions[0]!;
		await controller.handle("/work/other", { kind: "terminal-open", value: "terminal-4", answers: {} });
		const second = sessions[1]!;

		expect(first.killed).toBe(true);
		expect(second.options?.cwd).toBe("/work/other");
		await controller.handle("/work/other", {
			kind: "terminal-input",
			value: "terminal-3",
			answers: { input: "old" },
		});
		await controller.handle("/work/other", {
			kind: "terminal-input",
			value: "terminal-4",
			answers: { input: "new" },
		});
		expect(first.writes).toEqual([]);
		expect(second.writes).toEqual(["new"]);
		expect(states.some(state => state.id === "terminal-3" && state.state === "running")).toBe(true);
		expect(states.at(-1)?.id).toBe("terminal-4");
		controller.close();
	});
});

describe("interactive shell launch", () => {
	it("uses the central shell with interactive args, not command-mode args", () => {
		expect(interactiveShellArgs("/bin/zsh")).toEqual(["-i"]);
		expect(interactiveShellArgs("/usr/bin/fish")).toEqual(["-i"]);
		expect(interactiveShellArgs("C:\\Windows\\System32\\cmd.exe")).toEqual([]);
		expect(interactiveShellArgs("/usr/bin/pwsh")).toEqual(["-NoLogo"]);
	});

	it("restores color while dropping unattended-command guards", () => {
		const env = interactiveShellEnv(
			{
				TERM: "dumb",
				CI: "true",
				NO_COLOR: "1",
				GPG_TTY: "not a tty",
				GIT_EDITOR: "true",
				PATH: "/bin",
			},
			"/bin/bash",
		);
		expect(env).toMatchObject({ SHELL: "/bin/bash", TERM: "xterm-256color", COLORTERM: "truecolor", PATH: "/bin" });
		expect(env.CI).toBeUndefined();
		expect(env.NO_COLOR).toBeUndefined();
		expect(env.GPG_TTY).toBeUndefined();
		expect(env.GIT_EDITOR).toBeUndefined();
	});
});
