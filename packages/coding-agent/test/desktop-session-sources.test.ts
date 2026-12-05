import { describe, expect, it } from "bun:test";
import { parseDesktopSessionLink } from "../src/modes/desktop/session-sources";

describe("Desktop session links", () => {
	it("distinguishes the same saved identity on a named SSH server from a local chat", () => {
		expect(parseDesktopSessionLink("omp://session/01abcdef-1234")).toEqual({
			id: "01abcdef-1234",
			server: undefined,
		});
		expect(parseDesktopSessionLink("omp://session/01abcdef-1234?server=work-box")).toEqual({
			id: "01abcdef-1234",
			server: "work-box",
		});
	});

	it.each([
		"omp://session/old/../id",
		"omp://session/id?server=first&server=second",
		"omp://session/id?server=-oProxyCommand",
		"omp://session/id?server=owner@workstation",
		"omp://session/id%2fother",
		"omp://session/id\n",
	])("rejects an ambiguous or non-alias link %j", link => {
		expect(() => parseDesktopSessionLink(link)).toThrow("Invalid session link");
	});
});
