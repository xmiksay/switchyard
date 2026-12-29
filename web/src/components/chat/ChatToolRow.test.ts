// @vitest-environment jsdom
import { mount } from "@vue/test-utils";
import { describe, expect, it } from "vitest";
import ChatToolRow from "./ChatToolRow.vue";

const row = (input: string) => ({ kind: "tool" as const, key: "k", id: "t1", name: "Bash", input, output: null, isError: false, done: true });

describe("ChatToolRow", () => {
  it("shows a whole input as YAML, a multi-line string as written", () => {
    const w = mount(ChatToolRow, { props: { row: row(JSON.stringify({ command: "echo a\necho b", timeout: 5 })) } });
    const text = w.find("pre").text();
    expect(text).toContain("command: |-\n  echo a\n  echo b");
    expect(text).toContain("timeout: 5");
    expect(text).not.toContain("\\n");
  });

  it("shows a cut input as text with its escapes undone", () => {
    const w = mount(ChatToolRow, { props: { row: row('{"command":"echo \\"a\\"\\necho b…') } });
    expect(w.find("pre").text()).toBe('{"command":"echo "a"\necho b…');
  });
});
