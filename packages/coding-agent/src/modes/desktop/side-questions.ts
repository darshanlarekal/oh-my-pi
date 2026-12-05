import { errorMessage } from "@oh-my-pi/pi-utils";
import { sanitizeDisplayLine, sanitizeDisplayText } from "../../extensibility/inventory/display-text";
import type { AgentSession } from "../../session/agent-session";
import { type BtwHistoryRecord, getBtwTurns } from "../../session/btw-history";
import { BtwSession } from "../../session/btw-session";
import type { DesktopSideQuestionTopic, DesktopSideQuestionUpdate } from "./binding";

function topic(record: BtwHistoryRecord): DesktopSideQuestionTopic {
	return {
		id: record.id,
		title: sanitizeDisplayLine(record.title || record.question),
		turns: getBtwTurns(record).map(({ question, answer, status, error }) => ({
			question: sanitizeDisplayText(question),
			answer: sanitizeDisplayText(answer),
			status,
			error: error && sanitizeDisplayText(error),
		})),
	};
}

type SideQuestionSession = Pick<
	AgentSession,
	"model" | "runEphemeralTurn" | "sessionManager" | "messages" | "isSessionTransitioning" | "isDisposed"
>;

export class DesktopSideQuestions {
	readonly #runner: BtwSession;
	#owner?: string;

	constructor(
		readonly session: SideQuestionSession,
		readonly publish: (update: DesktopSideQuestionUpdate) => void,
	) {
		this.#runner = new BtwSession(session, event => {
			if (this.#owner !== session.sessionManager.getSessionId()) return;
			switch (event.type) {
				case "btw_record":
					publish({ kind: "topic", topic: topic(event.record) });
					break;
				case "btw_delta":
					publish({ kind: "delta", topicId: event.recordId, text: sanitizeDisplayText(event.delta) });
					break;
				case "notice":
					publish({ kind: "notice", error: sanitizeDisplayText(event.message) });
					break;
			}
		});
	}

	async history(): Promise<void> {
		const id = this.session.sessionManager.getSessionId();
		let update: DesktopSideQuestionUpdate;
		try {
			update = { kind: "history", topics: (await this.#runner.history()).map(topic) };
		} catch (error) {
			update = { kind: "history", topics: [], error: errorMessage(error) };
		}
		if (id === this.session.sessionManager.getSessionId()) this.publish(update);
	}

	async ask(question: string, recordId?: string): Promise<void> {
		const id = this.session.sessionManager.getSessionId();
		try {
			const topicId = await this.#ask(question, recordId);
			if (topicId) this.publish({ kind: "submitted", topicId });
		} catch (error) {
			if (id === this.session.sessionManager.getSessionId()) {
				this.publish({ kind: "submitted", error: errorMessage(error) });
			}
		}
	}

	async command(question: string): Promise<void> {
		if (!question) this.publish({ kind: "open" });
		else {
			const topicId = await this.#ask(question);
			if (topicId) this.publish({ kind: "open", topicId });
		}
	}

	async #ask(question: string, recordId?: string): Promise<string | undefined> {
		if (this.session.isDisposed || this.session.isSessionTransitioning) {
			throw new Error("Wait for the session to be ready before asking a side question.");
		}
		if (!this.session.messages.some(message => message.role === "user")) {
			throw new Error("Send a message in the main chat before asking a side question.");
		}
		const id = this.session.sessionManager.getSessionId();
		this.#owner = id;
		const record = await this.#runner.ask(question, recordId);
		if (id === this.session.sessionManager.getSessionId()) return record.id;
	}

	cancel(): void {
		this.#runner.cancel();
	}

	close(): Promise<void> {
		return this.#runner.close();
	}
}
