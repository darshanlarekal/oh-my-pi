import { Cron } from "croner";

export interface AutomationCron {
	expression: string;
	timezone: string;
}

export function normalizeAutomationCron(expression: string, timezone: string): AutomationCron {
	expression = expression.trim().replaceAll(/\s+/g, " ");
	if (expression.length > 160 || expression.split(" ").length !== 5) {
		throw new Error("Cron: enter five fields (minute, hour, day, month, weekday).");
	}
	try {
		timezone = new Intl.DateTimeFormat(undefined, { timeZone: timezone.trim() || undefined }).resolvedOptions()
			.timeZone;
	} catch {
		throw new Error("Time zone: enter an IANA name such as UTC or America/New_York.");
	}
	return { expression, timezone };
}

export function nextAutomationCron(cron: AutomationCron, now: number): number {
	let next: Date | null;
	try {
		next = new Cron(cron.expression, { mode: "5-part", timezone: cron.timezone }).nextRun(new Date(now));
	} catch {
		throw new Error("Cron: invalid expression. Use five fields, for example 0 9 * * MON-FRI.");
	}
	if (!next) throw new Error("Cron: this expression has no future run.");
	return next.getTime();
}
