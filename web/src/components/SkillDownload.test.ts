// @vitest-environment jsdom
import { mount } from "@vue/test-utils";
import { describe, expect, it } from "vitest";
import SkillDownload from "./SkillDownload.vue";

describe("SkillDownload", () => {
  it("links the server's skill zip as a download and shows the install command", () => {
    const w = mount(SkillDownload);
    const link = w.get("a");
    expect(link.attributes("href")).toBe("/skill/switchyard.zip");
    expect(link.attributes("download")).toBeDefined();
    expect(w.text()).toContain("unzip -tq switchyard.zip && rm -rf ~/.claude/skills/switchyard && unzip -q -d ~/.claude/skills/ switchyard.zip");
    expect(w.text()).toContain("~/.claude/skills/switchyard/");
  });
});
