import { expect, test } from "bun:test";
import * as fs from "node:fs/promises";
import { TempDir } from "@oh-my-pi/pi-utils";
import { exportDesktopSession } from "../src/modes/desktop/export-session";

test("an in-window export does not replace existing data and publishes a new file after rendering", async () => {
	await using temp = await TempDir.create("@desktop-export-");
	const existing = temp.join("existing.html");
	const html = "<!doctype html><title>Saved conversation</title>";
	await Bun.write(existing, "Original data");
	const writer = {
		async exportToHtml(destination?: string): Promise<string> {
			if (!destination) throw new Error("Missing destination");
			await Bun.write(destination, html);
			return destination;
		},
	};
	await expect(exportDesktopSession(writer, existing, false)).rejects.toThrow("already exists");
	expect(await Bun.file(existing).text()).toBe("Original data");
	const saved = await exportDesktopSession(writer, temp.join("conversation"), false);
	expect(await Bun.file(saved).text()).toBe(html);
	expect((await fs.readdir(temp.path())).sort()).toEqual(["conversation.html", "existing.html"]);
});
