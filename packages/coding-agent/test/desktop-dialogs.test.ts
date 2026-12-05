import { describe, expect, it, vi } from "bun:test";
import type { DesktopBinding, DesktopDialog } from "../src/modes/desktop/binding";
import { createDesktopUIContext, DesktopDialogQueue } from "../src/modes/desktop/dialogs";

interface FakeBinding {
	binding: Pick<DesktopBinding, "setDialog" | "setStatus">;
	dialogs: (DesktopDialog | null)[];
	current(): DesktopDialog | null;
}

function fakeBinding(): FakeBinding {
	const dialogs: (DesktopDialog | null)[] = [];
	let current: DesktopDialog | null = null;
	return {
		dialogs,
		binding: {
			setDialog: dialog => {
				current = dialog;
				dialogs.push(dialog);
			},
			setStatus: () => {},
		},
		current: () => current,
	};
}

function activeId(fake: FakeBinding): string {
	const dialog = fake.current();
	if (!dialog) throw new Error("no dialog is presented");
	return dialog.id;
}

describe("DesktopDialogQueue", () => {
	it("ignores a stale answer after the next request is shown", async () => {
		const fake = fakeBinding();
		const queue = new DesktopDialogQueue(fake.binding);
		const first = queue.present({ title: "First", fields: [] });
		const firstId = activeId(fake);
		queue.handle({ kind: "answer", value: firstId, answers: { choice: "a" } });
		expect(await first).toEqual({ kind: "submit", answers: { choice: "a" } });

		const second = queue.present({ title: "Second", fields: [] });
		const secondId = activeId(fake);
		expect(secondId).not.toBe(firstId);
		expect(queue.handle({ kind: "answer", value: firstId, answers: { choice: "stale" } })).toBe(false);
		expect(fake.current()?.title).toBe("Second");
		queue.handle({ kind: "answer", value: secondId, answers: { choice: "b" } });
		expect(await second).toEqual({ kind: "submit", answers: { choice: "b" } });
	});

	it("keeps an invalid submit open and reports why", async () => {
		const fake = fakeBinding();
		const queue = new DesktopDialogQueue(fake.binding);
		const invalid: string[] = [];
		const answer = queue.present({
			title: "Form",
			fields: [],
			validate: values => (values.branch ? undefined : "Branch is required."),
			onInvalid: message => invalid.push(message),
		});
		const id = activeId(fake);
		expect(queue.handle({ kind: "answer", value: id, answers: { branch: "" } })).toBe(true);
		expect(invalid).toEqual(["Branch is required."]);
		expect(fake.current()?.id).toBe(id);
		queue.handle({ kind: "answer", value: id, answers: { branch: "main" } });
		expect(await answer).toEqual({ kind: "submit", answers: { branch: "main" } });
	});

	it("times out with the latest edited values", async () => {
		vi.useFakeTimers();
		try {
			const fake = fakeBinding();
			const queue = new DesktopDialogQueue(fake.binding);
			const answer = queue.present({
				title: "Timed",
				fields: [],
				timeout: 10,
				timeoutOutcome: values => ({ kind: "submit", answers: values }),
			});
			const id = activeId(fake);
			queue.handle({ kind: "edit", value: id, answers: { branch: "edited" } });
			vi.advanceTimersByTime(10);
			expect(await answer).toEqual({ kind: "submit", answers: { branch: "edited" } });
		} finally {
			vi.useRealTimers();
		}
	});

	it("cancels everything on shutdown without approving", async () => {
		const fake = fakeBinding();
		const queue = new DesktopDialogQueue(fake.binding);
		const active = queue.present({ title: "Active", fields: [] });
		const waiting = queue.present({ title: "Waiting", fields: [] });
		queue.shutdown();
		expect(await active).toEqual({ kind: "cancel" });
		expect(await waiting).toEqual({ kind: "cancel" });
		expect(fake.current()).toBeNull();
	});
});

it("offers a multiline editor and retains line breaks in a textarea answer", async () => {
	const fake = fakeBinding();
	const queue = new DesktopDialogQueue(fake.binding);
	const ui = createDesktopUIContext(fake.binding, queue);
	const answer = ui.formDialog!('<form><label>Notes<textarea name="notes" required></textarea></label></form>');
	const dialog = fake.current()!;
	expect(dialog.fields[0].kind).toBe("textarea");
	queue.handle({ kind: "answer", value: dialog.id, answers: { [dialog.fields[0].id]: "first\nsecond" } });
	expect((await answer)?.data).toEqual({ notes: "first\nsecond" });
});
