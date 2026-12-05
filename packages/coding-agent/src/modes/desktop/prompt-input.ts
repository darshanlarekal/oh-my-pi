/**
 * Turn a desktop `send` gesture into the prompt the worker gives `AgentSession`.
 *
 * Attachments are explicit absolute paths the user attached in the native composer. Text files
 * become `@path` context mentions; images go through OMP's image loading. A user-selected image
 * carries its source path so the session's attachment notice can tell the model where the file
 * is; a pasted bitmap's private tempfile is not referenced. Nothing is read from a path the
 * action did not list.
 */
import type { Stats } from "node:fs";
import { stat } from "node:fs/promises";
import * as path from "node:path";
import type { ImageContent } from "@oh-my-pi/pi-ai";
import { formatBytes, isProbablyBinary, isRecord } from "@oh-my-pi/pi-utils";
import { loadImageInput } from "../../utils/image-loading";
import { tagImageAttachmentSource } from "../../utils/image-source";
import type { DesktopAction } from "./binding";

/** One message can carry at most this many files or images. */
export const MAX_DESKTOP_ATTACHMENTS = 8;
/** A file is refused above this size. */
export const MAX_DESKTOP_ATTACHMENT_BYTES = 20 * 1024 * 1024;
/** All attachments of one message together. */
export const MAX_DESKTOP_ATTACHMENTS_TOTAL_BYTES = 40 * 1024 * 1024;

export interface DesktopPromptSession {
	readonly sessionManager: { getCwd(): string };
}

export interface PreparedDesktopPrompt {
	text: string;
	images?: ImageContent[];
	streamingBehavior: "steer" | "followUp";
}

type AttachmentKind = "image" | "file";

interface DesktopAttachment {
	readonly path: string;
	readonly name: string;
	readonly kind: AttachmentKind;
	/** A pasted bitmap: its private tempfile lives only until the native composer clears it. */
	readonly temporary: boolean;
}

/**
 * Validate a desktop send payload and prepare the exact arguments for `AgentSession.prompt`.
 * A rejection means the worker must not call `prompt`; the native draft and its attachments
 * stay in place.
 */
export async function prepareDesktopPrompt(
	action: DesktopAction,
	session: DesktopPromptSession,
): Promise<PreparedDesktopPrompt> {
	if (action.kind !== "send") throw new Error(`Unsupported desktop action: ${action.kind}.`);
	const behavior = parseBehavior(action.answers.behavior);
	const attachments = parseAttachments(action.answers.attachments);
	if (action.value.trim().length === 0 && attachments.length === 0) {
		throw new Error("Enter a message or attach a file.");
	}

	const cwd = session.sessionManager.getCwd();
	const images: ImageContent[] = [];
	const fileRefs: string[] = [];
	const seen = new Set<string>();
	let totalBytes = 0;

	for (const attachment of attachments) {
		if (!path.isAbsolute(attachment.path)) {
			throw new Error(`Cannot attach ${attachment.name}: use an absolute path.`);
		}
		if (seen.has(attachment.path)) {
			throw new Error(`${attachment.name} is attached more than once.`);
		}
		seen.add(attachment.path);

		let info: Stats;
		try {
			info = await stat(attachment.path);
		} catch (error) {
			throw new Error(`Cannot attach ${attachment.name}: ${describe(error)}.`);
		}
		if (!info.isFile()) {
			throw new Error(`Cannot attach ${attachment.name}: only regular files are supported.`);
		}
		if (info.size > MAX_DESKTOP_ATTACHMENT_BYTES) {
			throw new Error(
				`Cannot attach ${attachment.name}: ${formatBytes(info.size)} exceeds the ${formatBytes(
					MAX_DESKTOP_ATTACHMENT_BYTES,
				)} limit.`,
			);
		}
		totalBytes += info.size;
		if (totalBytes > MAX_DESKTOP_ATTACHMENTS_TOTAL_BYTES) {
			throw new Error(`Attachments are limited to ${formatBytes(MAX_DESKTOP_ATTACHMENTS_TOTAL_BYTES)} in total.`);
		}

		if (attachment.kind === "image") {
			try {
				const loaded = await loadImageInput({ path: attachment.path, cwd, autoResize: false });
				if (!loaded) {
					throw new Error(`Unsupported image. Use PNG, JPEG, GIF, or WebP.`);
				}
				const content: ImageContent = {
					type: "image",
					data: loaded.data,
					mimeType: loaded.mimeType,
				};
				images.push(
					attachment.temporary ? content : tagImageAttachmentSource(content, loaded.resolvedPath, "image"),
				);
			} catch (error) {
				throw new Error(`Cannot attach ${attachment.name}: ${describe(error)}.`);
			}
		} else {
			let binary: boolean;
			try {
				binary = await isProbablyBinary(attachment.path);
			} catch (error) {
				throw new Error(`Cannot attach ${attachment.name}: ${describe(error)}.`);
			}
			if (binary) {
				throw new Error(`Cannot attach ${attachment.name}: only text files and images are supported.`);
			}
			fileRefs.push(mention(attachment.path));
		}
	}

	return {
		text: composeText(action.value.trim(), fileRefs, images.length),
		...(images.length > 0 ? { images } : {}),
		streamingBehavior: behavior === "queue" ? "followUp" : "steer",
	};
}

function parseBehavior(value: string | undefined): "queue" | "steer" {
	const normalized = value?.trim() ?? "";
	if (normalized.length === 0) return "queue";
	if (normalized === "queue" || normalized === "steer") return normalized;
	throw new Error(`Invalid follow-up behavior: ${normalized}. Choose Queue or Steer.`);
}

function parseAttachments(raw: string | undefined): DesktopAttachment[] {
	if (raw === undefined || raw.trim().length === 0) return [];
	let parsed: unknown;
	try {
		parsed = JSON.parse(raw);
	} catch {
		throw new Error("Attachments could not be read. Remove them and attach again.");
	}
	if (!Array.isArray(parsed)) {
		throw new Error("Attachments could not be read. Remove them and attach again.");
	}
	if (parsed.length > MAX_DESKTOP_ATTACHMENTS) {
		throw new Error(`Attach up to ${MAX_DESKTOP_ATTACHMENTS} files per message.`);
	}
	return parsed.map((value, index): DesktopAttachment => {
		if (!isRecord(value)) {
			throw new Error(`Attachment ${index + 1} could not be read. Remove it and attach again.`);
		}
		const filePath = typeof value.path === "string" ? value.path : "";
		if (filePath.trim().length === 0) {
			throw new Error(`Attachment ${index + 1} has no path. Remove it and attach again.`);
		}
		const kind = value.kind;
		if (kind !== "image" && kind !== "file") {
			throw new Error(`Attachment ${index + 1} has an unsupported kind. Remove it and attach again.`);
		}
		if (value.temporary !== undefined && typeof value.temporary !== "boolean") {
			throw new Error(`Attachment ${index + 1} has an unsupported flag. Remove it and attach again.`);
		}
		const name =
			typeof value.name === "string" && value.name.trim().length > 0
				? value.name.trim()
				: path.basename(filePath) || filePath;
		return { path: filePath, name, kind, temporary: value.temporary === true };
	});
}

function composeText(text: string, fileRefs: readonly string[], imageCount: number): string {
	const lines: string[] = [];
	if (text.length > 0) lines.push(text);
	lines.push(...fileRefs);
	for (let index = 1; index <= imageCount; index++) {
		lines.push(`[Image #${index}]`);
	}
	return lines.join("\n");
}

/** A `@path` auto-read mention when the path survives the mention grammar, else a plain ref. */
function mention(absolutePath: string): string {
	if (/["\r\n]/u.test(absolutePath)) return `Attached file: \`${absolutePath}\``;
	return `@"${absolutePath}"`;
}

function describe(error: unknown): string {
	const message = error instanceof Error ? error.message : String(error);
	const cleaned = message.replace(/[.\s]+$/u, "");
	return cleaned.length > 0 ? cleaned : "unreadable file";
}
