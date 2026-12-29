// @vitest-environment jsdom
import { mount, RouterLinkStub } from "@vue/test-utils";
import { describe, expect, it } from "vitest";
import { INPUT_CONTAINS_SECRET, INPUT_STATE, INPUT_TRUNCATED } from "@/api";
import type { AgentRunInputs, CommandRunInputs, RunStatus } from "@/api";
import RunInputsPanel from "./RunInputsPanel.vue";

const SHA = "0123456789abcdef0123456789abcdef01234567";

const agent: AgentRunInputs = {
  kind: "agent",
  prompt: "Say kolecko.",
  system_prompt: null,
  model: "sonnet",
  effort: null,
  max_budget_usd: "1",
  permission_mode: "default",
  allowed_tools: ["Read"],
  disallowed_tools: ["AskUserQuestion"],
  files: [".claude/settings.json"],
  reach: { crm: ["get-item", "list-items"] },
  env: { API_KEY: "***", MODE: "fast" },
  session: null,
  max_duration_ms: 60000,
  setup: [
    { kind: "checkout", path: "repo", url: "https://git.example/r.git", git_ref: "main", depth: 1, username: null, authenticated: true, result: { exit_code: 0, timed_out: false, duration_ms: 1200, commit: SHA } },
    { kind: "run", cwd: "repo", script: "make deps", env: {}, max_duration_ms: 30000 },
  ],
};

const mountPanel = (inputs: AgentRunInputs | CommandRunInputs | null, input: unknown, status: RunStatus = "succeeded", snapshot: unknown = null) =>
  mount(RunInputsPanel, { props: { inputs, input, status, snapshot }, global: { stubs: { RouterLink: RouterLinkStub } } });

describe("RunInputsPanel", () => {
  it("renders nothing without recorded inputs", () => {
    expect(mountPanel(null, { vars: {} }).html()).toBe("<!--v-if-->");
  });

  it("shows an agent run's prompt, params, reach, masked env and checkout commit", () => {
    const w = mountPanel(agent, { vars: { word: "kolecko" } });
    const text = w.text();
    expect(text).toContain("Say kolecko.");
    expect(text).toContain("word");
    expect(text).toContain("get-item, list-items");
    expect(text).toContain(".claude/settings.json");
    const values = w.findAll("[data-value]").map((v) => v.text());
    expect(values).toContain("***");
    expect(values).toContain("fast");
    expect(w.find("[data-commit]").text()).toBe(`commit ${SHA}`);
    const results = w.findAll("[data-result]").map((r) => r.text());
    expect(results[0]).toContain("exit 0");
    expect(results[1]).toContain("not run");
  });

  it("shows a command run's script and its whole input as params", () => {
    const command: CommandRunInputs = { kind: "command", script: "echo \"$NAME\"", env: { NAME: "x" }, state_file: false, max_duration_ms: 1000, setup: [] };
    const w = mountPanel(command, { NAME: "x" });
    expect(w.text()).toContain('echo "$NAME"');
    expect(w.text()).toContain("no setup");
    expect(w.findAll("[data-value]").map((v) => v.text())).toEqual(["x", "x"]);
  });

  it("shows a setup step without a result as pending while the run is live", () => {
    const results = (status: RunStatus) => mountPanel(agent, { vars: {} }, status).findAll("[data-result]").map((r) => r.text());
    expect(results("queued")[1]).toBe("pending");
    expect(results("running")[1]).toBe("running…");
    expect(results("cancelled")[1]).toBe("not run");
  });

  it("shows the server's markers as badges", () => {
    const command: CommandRunInputs = {
      kind: "command",
      script: `echo long${INPUT_TRUNCATED}`,
      env: { SY_STATE_COUNT: INPUT_STATE, URL: INPUT_CONTAINS_SECRET },
      state_file: true,
      max_duration_ms: 1000,
      setup: [{ kind: "checkout", path: "r", url: INPUT_CONTAINS_SECRET, git_ref: "main", depth: null, username: null, authenticated: false, result: { exit_code: null, timed_out: false, duration_ms: 3 } }],
    };
    const w = mountPanel(command, {});
    expect(w.findAll("[data-marker]").map((m) => m.attributes("data-marker"))).toEqual(["truncated", "state", "secret", "secret"]);
    expect(w.text()).toContain("echo long");
    expect(w.text()).not.toContain(INPUT_TRUNCATED);
    expect(w.text()).not.toContain(INPUT_CONTAINS_SECRET);
    expect(w.find("[data-result]").text()).toContain("failed to start");
  });

  it("highlights the params where the run's template substituted them", () => {
    const snapshot = { kind: "agent", agent: { spec: { prompt_template: "Say {{word}}." } } };
    const w = mountPanel(agent, { vars: { word: "kolecko" } }, "succeeded", snapshot);
    const marks = w.findAll("[data-prompt] [data-param]");
    expect(marks.map((m) => [m.attributes("data-param"), m.text()])).toEqual([["word", "kolecko"]]);
    expect(w.find("[data-prompt]").text()).toBe("Say kolecko.");
    expect(mountPanel(agent, { vars: { word: "other" } }, "succeeded", snapshot).find("[data-prompt]").exists()).toBe(false);
  });
});
