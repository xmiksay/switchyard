// @vitest-environment jsdom
import { mount } from "@vue/test-utils";
import { describe, expect, it } from "vitest";
import ChatToolRow from "./ChatToolRow.vue";

const row = (input: string, output: string | null = null) => ({
  kind: "tool" as const,
  key: "k",
  id: "t1",
  name: "Bash",
  input,
  output,
  isError: false,
  done: true,
});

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

  it("shows a JSON output formatted in the code viewer, any other output as written", () => {
    const json = mount(ChatToolRow, { props: { row: row("{}", '{"b":[1],"a":"x"}') } });
    const pres = json.findAll("pre");
    expect(pres).toHaveLength(2);
    expect(pres[1]!.text()).toBe('{\n  "a": "x",\n  "b": [\n    1\n  ]\n}');
    expect(json.text()).toContain("output · json");

    const text = mount(ChatToolRow, { props: { row: { ...row("{}", '{"cut…'), isError: true } } });
    expect(text.findAll("pre")[1]!.text()).toBe('{"cut…');
    expect(text.text()).toContain("error · text");
  });

  it("frames a failed tool's output as an error, a successful one plainly", () => {
    const failed = mount(ChatToolRow, { props: { row: { ...row("{}", "boom"), isError: true } } });
    const block = failed.findAll("pre")[1]!.element.parentElement!;
    expect(block.className).toContain("border-error/60");
    expect(block.className).not.toContain("border-border");

    const ok = mount(ChatToolRow, { props: { row: row("{}", "fine") } });
    const plain = ok.findAll("pre")[1]!.element.parentElement!;
    expect(plain.className).toContain("border-border");
    expect(plain.className).not.toContain("error");
    // Classes only: the CSP forbids inline styles.
    expect(failed.html()).not.toContain("style=");
  });
});
