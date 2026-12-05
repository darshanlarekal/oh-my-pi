/**
 * Questions, approvals and HTML forms on the native surface.
 *
 * One dialog is visible at a time; requests queue FIFO. Only the visible
 * request's id can settle it, so a stale answer can never answer the next
 * question. Dismissal is always a cancellation, never an approval.
 */
import type {
	ExtensionApprovalAnswer,
	ExtensionApprovalPrompt,
	ExtensionFormDialogResult,
	ExtensionUIContext,
	ExtensionUIDialogOptions,
} from "../../extensibility/extensions/types";
import { getExtensionUISelectOptionLabel } from "../../extensibility/extensions/types";
import { createNoOpUIContext } from "../../extensibility/extensions/noop-ui-context";
import type { ChoiceField, HtmlForm, TextField } from "../../tools/html-form/parse";
import { parseHtmlForm, spansText } from "../../tools/html-form/parse";
import {
	cardQuestion,
	choiceValue,
	defaultFormData,
	fieldError,
	fieldQuestions,
	isArrayChoice,
	textValue,
} from "../../tools/html-form/data";
import type { DesktopAction, DesktopBinding, DesktopDialog, DesktopField } from "./binding";

export type DialogOutcome = { kind: "submit"; answers: Record<string, string> } | { kind: "cancel" };

export interface DialogRequest {
	title: string;
	fields: DesktopField[];
	/** Return an error message to keep the dialog open with the user's values. */
	validate?: (answers: Record<string, string>) => string | undefined;
	timeout?: number;
	signal?: AbortSignal;
	/** Outcome when the deadline elapses, from the last edited values. */
	timeoutOutcome?: (answers: Record<string, string>) => DialogOutcome;
	onEdit?: (answers: Record<string, string>) => void;
	onInvalid?: (message: string) => void;
}

interface Entry {
	request: DialogRequest;
	settle: (outcome: DialogOutcome) => void;
	latest: Record<string, string>;
	id: string;
	removeAbort?: () => void;
	timer?: ReturnType<typeof setTimeout>;
}

let counter = 0;

/** FIFO requests for one chat, regardless of which chat is visible. */
export class DesktopDialogQueue {
	#binding: Pick<DesktopBinding, "setDialog">;
	#pending: Entry[] = [];
	#active: Entry | undefined;

	constructor(binding: Pick<DesktopBinding, "setDialog">) {
		this.#binding = binding;
	}

	present(request: DialogRequest): Promise<DialogOutcome> {
		const signal = request.signal;
		if (signal?.aborted) return Promise.resolve({ kind: "cancel" });
		const deferred = Promise.withResolvers<DialogOutcome>();
		const entry: Entry = { request, settle: deferred.resolve, latest: {}, id: "" };
		if (signal) {
			const abort = () => {
				if (this.#active === entry) {
					this.#finish(entry, { kind: "cancel" });
				} else {
					const index = this.#pending.indexOf(entry);
					if (index < 0) return;
					this.#pending.splice(index, 1);
					deferred.resolve({ kind: "cancel" });
				}
			};
			signal.addEventListener("abort", abort, { once: true });
			entry.removeAbort = () => signal.removeEventListener("abort", abort);
		}
		this.#pending.push(entry);
		this.#showNext();
		return deferred.promise;
	}

	/** Handle an answer/cancel/edit for the visible dialog. Returns whether it was consumed. */
	handle(action: DesktopAction): boolean {
		const active = this.#active;
		if (!active || action.value !== active.id) return false;
		if (action.kind === "edit") {
			active.latest = action.answers;
			this.#resetTimer(active);
			active.request.onEdit?.(action.answers);
			return true;
		}
		if (action.kind === "answer") {
			const message = active.request.validate?.(action.answers);
			if (message) {
				active.request.onInvalid?.(message);
				return true;
			}
			this.#finish(active, { kind: "submit", answers: action.answers });
			return true;
		}
		if (action.kind === "cancel") {
			this.#finish(active, { kind: "cancel" });
			return true;
		}
		return false;
	}

	/** Settle everything as cancelled without approving. */
	shutdown(): void {
		const entries = this.#active ? [this.#active, ...this.#pending] : [...this.#pending];
		this.#active = undefined;
		this.#pending.length = 0;
		for (const entry of entries) {
			this.#clearTimer(entry);
			entry.removeAbort?.();
			entry.settle({ kind: "cancel" });
		}
		this.#binding.setDialog(null);
	}

	#showNext(): void {
		if (this.#active) return;
		const next = this.#pending.shift();
		if (!next) return;
		this.#active = next;
		next.id = `dialog-${Date.now()}-${++counter}`;
		const dialog: DesktopDialog = { id: next.id, title: next.request.title, fields: next.request.fields };
		this.#binding.setDialog(dialog);
		this.#resetTimer(next);
	}

	#finish(entry: Entry, outcome: DialogOutcome): void {
		this.#clearTimer(entry);
		entry.removeAbort?.();
		this.#active = undefined;
		this.#binding.setDialog(null);
		entry.settle(outcome);
		queueMicrotask(() => this.#showNext());
	}

	#resetTimer(entry: Entry): void {
		this.#clearTimer(entry);
		const timeout = entry.request.timeout;
		if (timeout === undefined || timeout <= 0) return;
		entry.timer = setTimeout(() => {
			if (this.#active !== entry) return;
			const outcome = entry.request.timeoutOutcome?.(entry.latest) ?? { kind: "cancel" };
			this.#finish(entry, outcome);
		}, timeout);
	}

	#clearTimer(entry: Entry): void {
		if (entry.timer !== undefined) {
			clearTimeout(entry.timer);
			entry.timer = undefined;
		}
	}
}

function dialogOptionsTimeout(options: ExtensionUIDialogOptions | undefined): number | undefined {
	return options?.timeout;
}

export function createDesktopUIContext(
	binding: Pick<DesktopBinding, "setStatus">,
	dialogs: DesktopDialogQueue,
): ExtensionUIContext {
	const base = createNoOpUIContext(() => false);
	const status = (message: string): void => {
		binding.setStatus(message);
	};
	const present = (request: DialogRequest): Promise<DialogOutcome> => dialogs.present(request);

	return {
		...base,
		supportsEditor: false,
		timeoutStartsOnPresentation: true,
		select: async (title, options, dialogOptions) => {
			dialogOptions?.onTimeoutStart?.();
			const items = options.map(option => getExtensionUISelectOptionLabel(option));
			const fields: DesktopField[] = [
				{
					id: "selection",
					label: title,
					kind: "select",
					options: items.map((label, index) => ({ id: String(index), label })),
					value: "",
					required: true,
				},
			];
			const outcome = await present({
				title,
				fields,
				timeout: dialogOptionsTimeout(dialogOptions),
				signal: dialogOptions?.signal,
				timeoutOutcome: () => {
					dialogOptions?.onTimeout?.();
					return { kind: "cancel" };
				},
				onEdit: answers => {
					if (answers.selection !== undefined) dialogOptions?.onTimeoutReset?.();
				},
			});
			if (outcome.kind !== "submit") return undefined;
			const index = Number(outcome.answers.selection);
			return Number.isInteger(index) ? items[index] : undefined;
		},
		confirm: async (title, message, dialogOptions) => {
			dialogOptions?.onTimeoutStart?.();
			const outcome = await present({
				title,
				fields: [
					{
						id: "confirmed",
						label: message.trim() || title,
						kind: "checkbox",
						options: [],
						value: "false",
						required: false,
					},
				],
				timeout: dialogOptionsTimeout(dialogOptions),
				signal: dialogOptions?.signal,
				timeoutOutcome: () => {
					dialogOptions?.onTimeout?.();
					return { kind: "submit", answers: { confirmed: "false" } };
				},
				onEdit: () => dialogOptions?.onTimeoutReset?.(),
			});
			return outcome.kind === "submit" && outcome.answers.confirmed === "true";
		},
		input: async (title, placeholder, dialogOptions) => {
			dialogOptions?.onTimeoutStart?.();
			const outcome = await present({
				title,
				fields: [
					{
						id: "value",
						label: placeholder?.trim() || title,
						kind: dialogOptions?.secret ? "password" : "text",
						options: [],
						value: "",
						required: false,
					},
				],
				timeout: dialogOptionsTimeout(dialogOptions),
				signal: dialogOptions?.signal,
				timeoutOutcome: () => {
					dialogOptions?.onTimeout?.();
					return { kind: "cancel" };
				},
				onEdit: () => dialogOptions?.onTimeoutReset?.(),
			});
			if (outcome.kind !== "submit") return undefined;
			return outcome.answers.value;
		},
		editor: async (title, prefill, dialogOptions) => {
			dialogOptions?.onTimeoutStart?.();
			const outcome = await present({
				title,
				fields: [{ id: "value", label: title, kind: "text", options: [], value: prefill ?? "", required: false }],
				timeout: dialogOptionsTimeout(dialogOptions),
				signal: dialogOptions?.signal,
				timeoutOutcome: () => {
					dialogOptions?.onTimeout?.();
					return { kind: "cancel" };
				},
				onEdit: () => dialogOptions?.onTimeoutReset?.(),
			});
			if (outcome.kind !== "submit") return undefined;
			return outcome.answers.value;
		},
		approve: async (prompt: ExtensionApprovalPrompt, dialogOptions) => {
			dialogOptions?.onTimeoutStart?.();
			const grants = prompt.grants ?? [];
			const options = [
				{ id: "once", label: "Allow once" },
				...(prompt.session ? [{ id: "session", label: prompt.session }] : []),
				...grants.flatMap((grant, index) => [
					{ id: `grant:${index}:session`, label: grant.label },
					{ id: `grant:${index}:always`, label: grant.alwaysLabel },
				]),
				{ id: "deny", label: "Deny" },
			];
			const outcome = await present({
				title: "Approve tool call",
				fields: [
					{
						id: "decision",
						label: prompt.full,
						kind: "select",
						options,
						value: "",
						required: true,
					},
				],
				timeout: dialogOptionsTimeout(dialogOptions),
				signal: dialogOptions?.signal,
				timeoutOutcome: () => {
					dialogOptions?.onTimeout?.();
					return { kind: "submit", answers: { decision: "deny" } };
				},
				onEdit: () => dialogOptions?.onTimeoutReset?.(),
			});
			if (outcome.kind !== "submit") return "deny";
			const decision = outcome.answers.decision;
			if (decision === "once" || decision === "session" || decision === "deny") return decision;
			const grant = /^grant:(\d+):(session|always)$/.exec(decision);
			if (!grant) return "deny";
			const source = grants[Number(grant[1])];
			if (!source) return "deny";
			return { grant: source.scope, always: grant[2] === "always" } satisfies ExtensionApprovalAnswer;
		},
		formDialog: async (html, dialogOptions) => {
			dialogOptions?.onTimeoutStart?.();
			const form = parseHtmlForm(html);
			const mapping = mapForm(form);
			let timedOut = false;
			let latest: Record<string, string> = {};
			const outcome = await present({
				title: formTitle(form),
				fields: mapping.fields,
				validate: answers => mapping.validate(answers),
				timeout: dialogOptionsTimeout(dialogOptions),
				signal: dialogOptions?.signal,
				timeoutOutcome: answers => {
					timedOut = true;
					dialogOptions?.onTimeout?.();
					return { kind: "submit", answers };
				},
				onEdit: answers => {
					latest = answers;
					dialogOptions?.onTimeoutReset?.();
				},
				onInvalid: message => status(message),
			});
			if (outcome.kind !== "submit") {
				dialogOptions?.onAbandon?.({ data: mapping.dataFrom(latest), timedOut: false });
				return undefined;
			}
			const result: ExtensionFormDialogResult = { data: mapping.dataFrom(outcome.answers), timedOut };
			return result;
		},
		notify: (message, type) => status(type ? `${type}: ${message}` : message),
		setStatus: (_key, value) => status(value ?? ""),
		setWorkingMessage: message => status(message ?? ""),
		setTitle: title => status(title),
		getLinkClicksAvailable: () => false,
		setEditorText: () => {},
		pasteToEditor: () => {},
		getEditorText: () => "",
		setWidget: () => {},
		setFooter: () => {},
		setHeader: () => {},
		custom: async () => undefined as never,
		onTerminalInput: () => () => {},
		rerenderMessage: () => {},
		refreshTranscript: () => {},
		addAutocompleteProvider: () => {},
		getToolsExpanded: () => false,
		setToolsExpanded: () => {},
	};
}

function formTitle(form: HtmlForm): string {
	for (const section of form.sections) {
		const title = spansText(section.title).trim();
		if (title) return title;
	}
	return "Question";
}

interface FormMapping {
	fields: DesktopField[];
	validate(answers: Record<string, string>): string | undefined;
	dataFrom(answers: Record<string, string>): ExtensionFormDialogResult["data"];
}

function mapForm(form: HtmlForm): FormMapping {
	const questions = fieldQuestions(form);
	const defaults = defaultFormData(form);
	const fields: DesktopField[] = [];
	const textFields: Array<{ id: string; field: TextField }> = [];
	const choiceFields: Array<{ id: string; otherId: string; field: ChoiceField }> = [];
	const cards: Array<{ id: string; name: string; yes: string; no: string }> = [];

	for (const [index, field] of form.fields.entries()) {
		const question = questions.get(field) ?? field.name;
		if (field.kind === "text") {
			const id = `text-${index}`;
			textFields.push({ id, field });
			fields.push({
				id,
				label: question,
				kind:
					field.type === "password"
						? "password"
						: field.type === "number" || field.type === "range"
							? "number"
							: field.type === "textarea"
								? "textarea"
								: "text",
				options: [],
				value: defaultText(defaults[field.name], field.value),
				required: field.required,
			});
			continue;
		}
		const id = `choice-${index}`;
		const otherId = `other-${index}`;
		const multi = isArrayChoice(field);
		const choices = field.options
			.filter(option => !option.disabled)
			.map((option, optionIndex) => ({
				id: String(field.options.indexOf(option)),
				label: spansText(option.label) || option.value || `Option ${optionIndex + 1}`,
			}));
		const selected = selectedOptionIds(field, defaults[field.name]);
		choiceFields.push({ id, otherId, field });
		fields.push({
			id,
			label: question,
			kind: multi ? "multi" : "select",
			options: choices,
			value: multi ? JSON.stringify(selected) : (selected[0] ?? ""),
			required: field.required && choices.length > 0,
		});
		if (field.other) {
			fields.push({
				id: otherId,
				label: `${question}: other answer`,
				kind: "text",
				options: [],
				value: "",
				required: false,
			});
		}
	}

	for (const [index, card] of form.cards.entries()) {
		if (!card.name) continue;
		const id = `card-${index}`;
		cards.push({ id, name: card.name, yes: card.yes, no: card.no });
		fields.push({
			id,
			label: cardQuestion(card),
			kind: "select",
			options: [
				{ id: "yes", label: card.yes },
				{ id: "no", label: card.no },
				{ id: "skip", label: "Skip" },
			],
			value: "skip",
			required: false,
		});
	}

	const build = (answers: Record<string, string>): ExtensionFormDialogResult["data"] => {
		const data = defaultFormData(form);
		for (const { id, field } of textFields) {
			const raw = answers[id] ?? "";
			const value = textValue(field, raw);
			if (typeof value === "string" && value.length === 0 && !field.required) delete data[field.name];
			else data[field.name] = value;
		}
		for (const { id, otherId, field } of choiceFields) {
			const selected = parseSelectedIds(answers[id]);
			const checked = new Set(selected.filter(index => index >= 0 && index < field.options.length));
			const other = answers[otherId];
			const value = choiceValue(field, checked, other);
			if (value === undefined) delete data[field.name];
			else data[field.name] = value;
		}
		for (const card of cards) {
			const answer = answers[card.id];
			if (answer === "yes") data[card.name] = true;
			else if (answer === "no") data[card.name] = false;
			else delete data[card.name];
		}
		return data;
	};

	return {
		fields,
		validate: answers => {
			const data = build(answers);
			for (const field of form.fields) {
				const error = fieldError(field, data[field.name]);
				if (error) return error;
			}
			return undefined;
		},
		dataFrom: build,
	};
}

function defaultText(value: unknown, fieldValue: string): string {
	if (typeof value === "string") return value;
	if (typeof value === "number") return String(value);
	return fieldValue;
}

function selectedOptionIds(field: ChoiceField, value: unknown): string[] {
	if (Array.isArray(value)) {
		const wanted = value.map(String);
		return field.options.flatMap((option, index) =>
			wanted.includes(option.value) || wanted.includes(spansText(option.label)) ? [String(index)] : [],
		);
	}
	if (typeof value === "string" && value.length > 0) {
		const index = field.options.findIndex(option => option.value === value || spansText(option.label) === value);
		if (index >= 0) return [String(index)];
	}
	return field.options.flatMap((option, index) => (option.checked ? [String(index)] : []));
}

function parseSelectedIds(value: string | undefined): number[] {
	if (!value) return [];
	if (value.startsWith("[")) {
		try {
			const parsed: unknown = JSON.parse(value);
			return Array.isArray(parsed)
				? parsed.flatMap(item =>
						typeof item === "string" ? [Number(item)] : typeof item === "number" ? [item] : [],
					)
				: [];
		} catch {
			return [];
		}
	}
	const index = Number(value);
	return Number.isInteger(index) ? [index] : [];
}
