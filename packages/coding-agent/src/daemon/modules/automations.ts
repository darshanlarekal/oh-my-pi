import { type } from "@oh-my-pi/omptype";
import { AUTOMATIONS_MODULE, AUTOMATIONS_MODULE_VERSION } from "../protocol";
import type { DaemonModule, ManagedChild, ModuleUnit } from "../module";

const Spawn = type({ application: "string", args: "string[]", cwd: "string", env: "Record<string, string>" });
const ChildState = type({ pid: "number", startedAt: "number", stdin: "number", stdout: "number", stderr: "number" });
const Snapshot = type({ revision: "number", child: ChildState });

function unitFor(child: ManagedChild, restored = false): ModuleUnit {
	const ready = Promise.withResolvers<void>();
	let output = "";
	child.onStdout(chunk => {
		if (restored) return;
		output += new TextDecoder().decode(chunk);
		if (output.includes("ready\n")) {
			restored = true;
			ready.resolve();
		} else if (output.length > 128) {
			ready.reject(new Error("Invalid reply from the automation runner."));
			child.kill();
		}
	});
	child.onStderr(() => {});
	const exited = child.exited.then(exit => {
		ready.reject(new Error("The automation runner exited before it was ready."));
		return { exitCode: exit.exitCode ?? (exit.signal ? 1 : 0) };
	});
	if (restored) ready.resolve();
	return {
		label: "Desktop automations",
		pids: () => [child.pid],
		ready: ready.promise,
		exited,
		busy: () => false,
		attach: tunnel => tunnel.close(),
		async stop() {
			child.closeInput();
			const kill = setTimeout(() => child.kill("SIGKILL"), 1_500);
			try {
				await exited;
			} finally {
				clearTimeout(kill);
			}
		},
		// Never store the launching desktop's environment (it can contain provider keys).
		snapshot: () => ({ revision: AUTOMATIONS_MODULE_VERSION, child: child.state() }),
	};
}

export const automationsModule: DaemonModule = {
	kind: AUTOMATIONS_MODULE,
	version: AUTOMATIONS_MODULE_VERSION,
	policy: () => ({ hold: "persist", idleMs: 0, onIdle: "stop", restart: "no", survive: "exec" }),
	open(context, request) {
		return unitFor(context.spawn(Spawn.assert(request.params)));
	},
	async restore(context, _request, state) {
		const snapshot = Snapshot(state);
		const parsed = snapshot instanceof type.errors ? ChildState(state) : snapshot.child;
		if (parsed instanceof type.errors) return undefined;
		const child = context.adoptChild(parsed);
		if (!child) return undefined;
		const unit = unitFor(child, true);
		if (!(snapshot instanceof type.errors) && snapshot.revision === AUTOMATIONS_MODULE_VERSION) return unit;
		// An older runner must release the profile before the current one can claim work.
		await unit.stop("automation runner upgraded");
		return undefined;
	},
};
