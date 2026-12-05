import { BUILTIN_SLASH_COMMANDS_INTERNAL, lookupBuiltinSlashCommand } from "../../slash-commands/builtin-registry";
import { parseSlashCommand, parseSubcommand } from "../../slash-commands/helpers/parse";
import type { ParsedSlashCommand, SlashCommandRuntime, SlashCommandSpec } from "../../slash-commands/types";

// The headless relocation handlers change the process directory. Desktop owns its
// project switch transaction, including the terminal, panes and pairing.
function desktopCommand(command: SlashCommandSpec): SlashCommandSpec | undefined {
	if (command.name === "fork") {
		return {
			...command,
			description: "Fork the whole session or through an earlier prompt",
			allowArgs: false,
			subcommands: undefined,
			subcommandOptional: undefined,
		};
	}
	if (
		command.name === "btw" ||
		command.name === "plan" ||
		(command.handle && command.name !== "move" && command.name !== "wt")
	) {
		return command;
	}
}

export const DESKTOP_BUILTINS: readonly SlashCommandSpec[] = BUILTIN_SLASH_COMMANDS_INTERNAL.map(desktopCommand).filter(
	command => command !== undefined,
);

interface Invocation {
	command: SlashCommandSpec;
	parsed: ParsedSlashCommand;
}

export function desktopBuiltin(text: string): Invocation | undefined {
	const parsed = parseSlashCommand(text);
	const builtin = parsed && lookupBuiltinSlashCommand(parsed.name);
	const command = builtin && desktopCommand(builtin);
	if (command) return { command, parsed };
}

interface DesktopSlashRuntime extends SlashCommandRuntime {
	plan: { planning: boolean; choose(mode: "build" | "plan"): void };
	openFork(): void;
	askSideQuestion(question: string): Promise<void>;
}

/** `true` consumes a local command; a string is the remaining prompt. */
export async function executeDesktopBuiltin(
	{ command, parsed }: Invocation,
	preparedText: string,
	runtime: DesktopSlashRuntime,
): Promise<true | string> {
	const hasAttachments = preparedText !== parsed.text;
	if (command.name === "plan") {
		const prompt = hasAttachments ? (parseSlashCommand(preparedText)?.args ?? "") : parsed.args;
		const next = prompt || !runtime.plan.planning ? "plan" : "build";
		runtime.plan.choose(next);
		return prompt || true;
	}
	if (hasAttachments) throw new Error(`Remove the attachments before running /${command.name}.`);
	if (command.name === "btw") {
		await runtime.askSideQuestion(parsed.args);
		return true;
	}
	if (parsed.args && !command.allowArgs) throw new Error(`/${command.name} does not take arguments.`);
	if (command.name === "fork") {
		runtime.openFork();
		return true;
	}
	if (command.name === "session" && parseSubcommand(parsed.args).verb === "delete") {
		throw new Error("Use the TUI to delete this session, or archive it from the desktop session menu.");
	}
	const result = await command.handle!(parsed, runtime);
	return result && "prompt" in result ? result.prompt : true;
}
