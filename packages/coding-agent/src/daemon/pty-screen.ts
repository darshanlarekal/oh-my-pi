import { Terminal } from "@oh-my-pi/pi-utils/vterm";
import type { DaemonPtyScreen } from "./protocol";

const SCREEN_ROWS = 600;

export interface PtyGrid {
	cols: number;
	rows: number;
}

export function ptyGrid(cols: number, rows: number): PtyGrid {
	if (!Number.isInteger(cols) || !Number.isInteger(rows) || cols < 20 || cols > 400 || rows < 4 || rows > 300) {
		throw new Error("Invalid terminal dimensions.");
	}
	return { cols, rows };
}

/** One screen per shell, not one parser or scrollback per attached window. */
export class PtyScreen {
	readonly #terminal: Terminal;
	readonly ready: Promise<void>;
	#pending: string[] | undefined;

	constructor(grid: PtyGrid, seed?: Promise<string>) {
		this.#terminal = new Terminal({ ...grid, scrollback: SCREEN_ROWS });
		if (!seed) {
			this.ready = Promise.resolve();
			return;
		}
		const queued: string[] = (this.#pending = []);
		this.ready = seed.then(output => {
			this.#terminal.write(output);
			for (const chunk of queued) this.#terminal.write(chunk);
			this.#pending = undefined;
		});
	}

	write(text: string): void {
		if (this.#pending) this.#pending.push(text);
		else this.#terminal.write(text);
	}

	resize({ cols, rows }: PtyGrid): void {
		this.#terminal.resize(cols, rows);
	}

	read(live: boolean): DaemonPtyScreen {
		const screen = this.#terminal.buffer.active;
		const start = Math.max(0, screen.length - SCREEN_ROWS);
		const cursor = screen.baseY + screen.cursorY;
		const cursorCol = Math.min(screen.cursorX, this.#terminal.cols - 1);
		const lines: string[] = [];
		for (let index = start; index < screen.length; index++) {
			const line = screen.getLine(index)?.translateToString(true) ?? "";
			lines.push(live && index === cursor ? line.padEnd(cursorCol + 1) : line);
		}
		while (lines.length && !lines.at(-1)) lines.pop();
		return live ? { lines, cursorRow: cursor - start, cursorCol } : { lines };
	}
}
