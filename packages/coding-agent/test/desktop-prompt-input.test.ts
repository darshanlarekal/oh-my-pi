import { afterEach, describe, expect, it } from "bun:test";
import * as fs from "node:fs/promises";
import * as path from "node:path";
import { TempDir } from "@oh-my-pi/pi-utils";
import type { DesktopAction } from "../src/modes/desktop/binding";
import {
	MAX_DESKTOP_ATTACHMENTS,
	MAX_DESKTOP_ATTACHMENT_BYTES,
	prepareDesktopPrompt,
} from "../src/modes/desktop/prompt-input";
import { imageAttachmentSource } from "../src/utils/image-source";

const PIXEL_PNG = Buffer.from(
	"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+M8AAAMBAQDJ/pLvAAAAAElFTkSuQmCC",
	"base64",
);

const dirs: TempDir[] = [];
afterEach(() => {
	for (const dir of dirs.splice(0)) dir.removeSync();
});

function temp(): TempDir {
	const dir = TempDir.createSync("@omp-desktop-prompt-");
	dirs.push(dir);
	return dir;
}

async function fixture(name: string, content: string | Uint8Array): Promise<string> {
	const file = temp().join(name);
	await Bun.write(file, content);
	return file;
}

function session(cwd = process.cwd()): { sessionManager: { getCwd(): string } } {
	return { sessionManager: { getCwd: () => cwd } };
}

function action(attachments: readonly unknown[] = [], behavior?: string, text = "hello"): DesktopAction {
	return {
		kind: "send",
		value: text,
		answers: {
			attachments: JSON.stringify(attachments),
			...(behavior === undefined ? {} : { behavior }),
		},
	};
}

describe("prepareDesktopPrompt", () => {
	it("maps queue and a missing behavior to followUp, and steer to steer", async () => {
		expect((await prepareDesktopPrompt(action([], "queue"), session())).streamingBehavior).toBe("followUp");
		expect((await prepareDesktopPrompt(action([], undefined), session())).streamingBehavior).toBe("followUp");
		expect((await prepareDesktopPrompt(action([], "steer"), session())).streamingBehavior).toBe("steer");
	});

	it("rejects an unknown behavior instead of guessing", async () => {
		await expect(prepareDesktopPrompt(action([], "interrupt"), session())).rejects.toThrow(
			/Invalid follow-up behavior/,
		);
	});

	it("adds a text attachment as an auto-read path reference and keeps the typed text", async () => {
		const file = await fixture("notes.txt", "line one\nline two\n");
		const prepared = await prepareDesktopPrompt(
			action([{ path: file, name: "notes.txt", kind: "file" }], "steer", "Use this file"),
			session(),
		);
		expect(prepared.text).toBe(`Use this file\n@"${file}"`);
		expect(prepared.images).toBeUndefined();
		expect(prepared.streamingBehavior).toBe("steer");
	});

	it("quotes a path with spaces so the file mention still resolves", async () => {
		const file = await fixture("my notes.txt", "notes");
		const prepared = await prepareDesktopPrompt(
			action([{ path: file, name: "my notes.txt", kind: "file" }]),
			session(),
		);
		expect(prepared.text).toBe(`hello\n@"${file}"`);
	});

	it("loads an image through the shared image path and tags its source", async () => {
		const file = await fixture("pixel.png", PIXEL_PNG);
		const prepared = await prepareDesktopPrompt(
			action([{ path: file, name: "pixel.png", kind: "image" }], "queue", ""),
			session(),
		);
		expect(prepared.text).toBe("[Image #1]");
		expect(prepared.images).toHaveLength(1);
		expect(prepared.images?.[0]).toMatchObject({ type: "image", mimeType: "image/png" });
		const source = imageAttachmentSource(prepared.images![0]!);
		expect(source?.kind).toBe("image");
		expect(source?.path.endsWith("pixel.png")).toBe(true);
	});

	it("does not tag a pasted bitmap with the private tempfile it was read from", async () => {
		const file = await fixture("pasted.png", PIXEL_PNG);
		const prepared = await prepareDesktopPrompt(
			action([{ path: file, name: "Pasted image 1", kind: "image", temporary: true }], "queue", ""),
			session(),
		);
		expect(prepared.text).toBe("[Image #1]");
		expect(imageAttachmentSource(prepared.images![0]!)).toBeUndefined();
	});

	it("rejects a missing file before any prompt can be sent", async () => {
		const missing = path.join(temp().path(), "missing.txt");
		await expect(
			prepareDesktopPrompt(action([{ path: missing, name: "missing.txt", kind: "file" }]), session()),
		).rejects.toThrow(/Cannot attach missing\.txt/);
	});

	it("rejects an oversized sparse file before any prompt can be sent", async () => {
		const large = temp().join("large.txt");
		await fs.writeFile(large, "");
		await fs.truncate(large, MAX_DESKTOP_ATTACHMENT_BYTES + 1);
		await expect(
			prepareDesktopPrompt(action([{ path: large, name: "large.txt", kind: "file" }]), session()),
		).rejects.toThrow(/exceeds the/);
	});

	it("rejects a binary file attached as text", async () => {
		const binary = await fixture("blob.bin", new Uint8Array([0, 1, 2, 3, 4]));
		await expect(
			prepareDesktopPrompt(action([{ path: binary, name: "blob.bin", kind: "file" }]), session()),
		).rejects.toThrow(/only text files and images/);
	});

	it("rejects malformed attachment JSON and more than the count cap", async () => {
		await expect(
			prepareDesktopPrompt({ kind: "send", value: "hi", answers: { attachments: "{" } }, session()),
		).rejects.toThrow(/could not be read/);
		const tooMany = Array.from({ length: MAX_DESKTOP_ATTACHMENTS + 1 }, (_, index) => ({
			path: `/tmp/${index}.txt`,
			name: `${index}.txt`,
			kind: "file",
		}));
		await expect(prepareDesktopPrompt(action(tooMany), session())).rejects.toThrow(/Attach up to 8 files/);
	});
});
