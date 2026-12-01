/** `omp desktop`: the native Rune workspace. */
import { Command } from "@oh-my-pi/pi-utils/cli";
import { parseArgs, reportCliUsageError } from "../cli/args";
import { launchHelp } from "./launch-help";

export default class Desktop extends Command {
	static description = "Open the native desktop workspace";
	static args = launchHelp.args;
	static flags = launchHelp.flags;
	static examples = ["omp desktop", "omp desktop --continue", "omp desktop --model anthropic/claude-sonnet-4-5"];
	static strict = false;

	async run(): Promise<void> {
		let parsed;
		try {
			parsed = parseArgs(this.argv);
		} catch (error) {
			if (reportCliUsageError(error)) {
				process.exitCode = 2;
				return;
			}
			throw error;
		}
		const { launchDesktop } = await import("../modes/desktop/launcher");
		try {
			await launchDesktop(parsed, this.argv);
		} catch (error) {
			process.stderr.write(`error: ${error instanceof Error ? error.message : String(error)}\n`);
			process.exitCode = 1;
		}
	}
}
