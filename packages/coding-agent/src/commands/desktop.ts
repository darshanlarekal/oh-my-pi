/** `omp desktop`: the native Rune workspace. */
import { Command, Flags } from "@oh-my-pi/pi-utils/cli";
import { parseArgs, reportCliUsageError } from "../cli/args";
import { launchDesktop } from "../modes/desktop/launcher";
import { registerDesktopSessionLinks } from "../modes/desktop/session-link-handler";
import { isDesktopSessionLink, parseDesktopSessionLink } from "../modes/desktop/session-sources";
import { launchHelp } from "./launch-help";

export default class Desktop extends Command {
	static description = "Open the native desktop workspace";
	static args = launchHelp.args;
	static flags = {
		...launchHelp.flags,
		"register-session-links": Flags.boolean({
			description: "Set this Linux binary as the opener for omp:// session links",
		}),
	};
	static examples = ["omp desktop", "omp desktop --continue", "omp desktop omp://session/<id>"];
	static strict = false;

	async run(): Promise<void> {
		const onlyArgument = this.argv.length === 1 ? this.argv[0] : undefined;
		const sessionLink = onlyArgument && isDesktopSessionLink(onlyArgument) ? onlyArgument : undefined;
		const args = sessionLink ? [] : this.argv;
		try {
			if (onlyArgument === "--register-session-links") {
				await registerDesktopSessionLinks();
				process.stdout.write("Registered omp:// session links for this user.\n");
				return;
			}
			if (sessionLink) parseDesktopSessionLink(sessionLink);
			const parsed = parseArgs(args);
			await launchDesktop(parsed, args, sessionLink);
		} catch (error) {
			if (reportCliUsageError(error)) {
				process.exitCode = 2;
				return;
			}
			process.stderr.write(`error: ${error instanceof Error ? error.message : String(error)}\n`);
			process.exitCode = 1;
		}
	}
}
