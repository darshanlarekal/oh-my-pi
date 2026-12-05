/**
 * Parent half of `omp desktop`: resolve the launch directory, create the native
 * window on the Bun main thread, then spawn the window coordinator worker and
 * run the Rune loop until the window closes. The coordinator spawns one agent
 * isolate per open chat.
 */
import { getProjectDir } from "@oh-my-pi/pi-utils";
import { getActiveProfile } from "@oh-my-pi/pi-utils/dirs";
import { workerHostEntry } from "@oh-my-pi/pi-utils/worker-host";
import type { Args } from "../../cli/args";
import { applyStartupCwd } from "../../cli/startup-cwd";
import { DESKTOP_WORKER_ARG } from "../../cli/worker-selectors";
import { createDesktopApp, resolveDesktopAddonPath } from "./binding";
import type { DesktopWindowLaunch } from "./session-wire";

const SHUTDOWN_TIMEOUT_MS = 15_000;

/** Open the native workspace. Returns once the worker has stopped. */
export async function launchDesktop(parsedArgs: Args, rawArgs: string[], sessionLink?: string): Promise<void> {
	if (process.platform !== "linux" || process.arch !== "x64") {
		throw new Error("omp desktop currently supports Linux x64 only.");
	}
	const entry = workerHostEntry();
	if (!entry) throw new Error("omp desktop requires the omp CLI entrypoint.");
	const addonPath = await resolveDesktopAddonPath();
	// The parent resolves --cwd and the home-directory launch rule once; the
	// worker must not chdir a shared process underneath the running UI.
	await applyStartupCwd(parsedArgs);
	parsedArgs.cwd = undefined;
	parsedArgs.allowHome = true;
	parsedArgs.mode = "desktop";
	const launch: DesktopWindowLaunch = {
		token: crypto.randomUUID(),
		addonPath,
		cwd: getProjectDir(),
		args: parsedArgs,
		argv: rawArgs,
		sessionLink,
	};
	const app = createDesktopApp(launch.token, addonPath);
	const profile = getActiveProfile();
	const options: Bun.WorkerOptions = { type: "module", argv: [DESKTOP_WORKER_ARG] };
	if (profile) {
		const env: Record<string, string> = {};
		for (const [key, value] of Object.entries(process.env)) {
			if (value !== undefined) env[key] = value;
		}
		env.OMP_PROFILE = profile;
		options.env = env;
	}
	const worker = new Worker(entry, options);
	worker.postMessage({ type: "window", launch });

	let workerError: Error | undefined;
	worker.addEventListener("error", event => {
		workerError = event.error instanceof Error ? event.error : new Error(String(event.error));
		app.close();
	});
	let fatalMessage: string | undefined;
	worker.addEventListener("message", event => {
		const message: unknown = event.data;
		if (typeof message === "object" && message !== null && "type" in message && message.type === "fatal") {
			if ("message" in message && typeof message.message === "string") fatalMessage = message.message;
		}
	});
	const exited = Promise.withResolvers<number>();
	worker.addEventListener("close", event => exited.resolve(event.code ?? 1));

	try {
		app.run();
	} catch (error) {
		worker.terminate();
		throw error;
	}

	try {
		worker.postMessage({ type: "shutdown" });
	} catch {
		// The worker exited before the window did; nothing is left to signal.
	}
	const code = await Promise.race([
		exited.promise,
		Bun.sleep(SHUTDOWN_TIMEOUT_MS).then(() => {
			worker.terminate();
			return 1;
		}),
	]);
	if (workerError) throw workerError;
	await Bun.sleep(0);
	if (fatalMessage) {
		process.stderr.write(`error: ${fatalMessage.split("\n")[0]}\n`);
		process.exitCode = 1;
		return;
	}
	if (code !== 0) {
		process.stderr.write("error: the desktop agent stopped unexpectedly.\n");
		process.exitCode = code;
	}
}
