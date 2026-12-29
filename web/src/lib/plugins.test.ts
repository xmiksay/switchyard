import { describe, expect, it } from "vitest";
import { ApiError } from "@/api";
import type { PluginApplyReport, PluginConfigView, PluginSummary, Verify } from "@/api";
import {
  applyBody,
  canConfirm,
  conflictsOf,
  emptyForm,
  fromPreset,
  generateSecret,
  pluginBadges,
  pluginLabel,
  previewKey,
  sortedChanges,
} from "./plugins";

const config: PluginConfigView[] = [
  { key: "base_url", kind: "base_url", description: null, default: "https://gitlab.com", value: "https://git.local" },
  { key: "token", kind: "token", description: null, has_value: true },
];

function summary(over: Partial<PluginSummary> = {}): PluginSummary {
  return {
    slug: "github",
    description: "",
    available_version: "1.1.0",
    installed: null,
    pending_changes: 0,
    missing_config: [],
    tags: [],
    ...over,
  };
}

const report: PluginApplyReport = {
  plugin: "github",
  version: "1.0.0",
  dry_run: true,
  objects: [
    { kind: "service", slug: "github", change: "unchanged" },
    { kind: "script", slug: "github-normalize", change: "created" },
  ],
  hooks: [{ kind: "hook", slug: "github-events", change: "updated" }],
  missing: [],
};

describe("plugin badges", () => {
  it("names the state of a card", () => {
    expect(pluginBadges(summary()).map((b) => b.label)).toEqual(["not installed"]);
    const labels = pluginBadges(
      summary({
        installed: { version: "1.0.0", status: "uninstalling", updated_at: "" },
        pending_changes: 3,
        missing_config: ["token"],
      }),
    ).map((b) => b.label);
    expect(labels).toEqual([
      "v1.0.0 (available v1.1.0)",
      "uninstall pending",
      "pending approval 3",
      "configuration missing",
    ]);
  });
});

describe("the token is write-only", () => {
  it("is never prefilled and a blank one is not sent", () => {
    const form = emptyForm(config);
    expect(form.secrets.token.value).toBe("");
    expect(form.params.base_url).toBe("https://git.local");
    expect(applyBody(form)).toEqual({ params: { base_url: "https://git.local" }, secrets: {} });
    form.secrets.token.value = "s3cret";
    expect(applyBody(form).secrets).toEqual({ token: { value: "s3cret", expires_at: null } });
  });
});

describe("preview, then confirm", () => {
  it("allows installing only what was previewed, without conflicts", () => {
    const body = applyBody(emptyForm(config));
    const key = previewKey("gitlab", body);
    expect(canConfirm(null, key)).toBe(false);
    expect(canConfirm({ key, report, conflicts: [] }, key)).toBe(true);
    expect(canConfirm({ key, report: null, conflicts: [{ kind: "service", slug: "gitlab", owner: "space" }] }, key)).toBe(false);
    const changed = previewKey("gitlab", { ...body, params: { base_url: "https://other" } });
    expect(canConfirm({ key, report, conflicts: [] }, changed)).toBe(false);
  });

  it("lists changes before what stays", () => {
    expect(sortedChanges(report).map((c) => c.change)).toEqual(["created", "updated", "unchanged"]);
  });

  it("reads the collisions of a 409", () => {
    const conflicts = [{ kind: "service", slug: "github", owner: "space" }];
    expect(conflictsOf(new ApiError(409, ["plugin_conflict"], { error: "plugin_conflict", conflicts }))).toEqual(
      conflicts,
    );
    expect(conflictsOf(new ApiError(422, ["invalid"]))).toEqual([]);
    expect(conflictsOf(new Error("x"))).toEqual([]);
  });
});

describe("changes and hooks", () => {
  it("labels an entry from a plugin", () => {
    expect(pluginLabel({ plugin: { slug: "github", version: "1.0.0" } })).toBe("from plugin github 1.0.0");
    expect(pluginLabel({ plugin: null })).toBeNull();
    expect(pluginLabel({})).toBeNull();
  });

  it("fills a hook's verify from a preset as a copy", () => {
    const preset: Verify = {
      preset: "hmac",
      header: "x-hub-signature-256",
      algorithm: "sha256",
      encoding: "hex",
      prefix: "sha256=",
      delivery_header: "x-github-delivery",
      type_header: "x-github-event",
      headers: [],
    };
    const filled = fromPreset(preset);
    expect(filled).toEqual(preset);
    filled.headers.push("user-agent");
    expect(preset.headers).toEqual([]);
  });

  it("generates a hex secret", () => {
    const s = generateSecret();
    expect(s).toMatch(/^[0-9a-f]{64}$/);
    expect(generateSecret()).not.toBe(s);
  });
});
