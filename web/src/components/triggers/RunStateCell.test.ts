// @vitest-environment jsdom
import { mount } from "@vue/test-utils";
import { describe, expect, it } from "vitest";
import RunStateCell from "./RunStateCell.vue";

describe("RunStateCell", () => {
  it("names a purged run instead of offering a dead one, and a missing run as a dash", () => {
    const purged = mount(RunStateCell, { props: { row: { run_id: "r1", run_status: null, run_outcome: null } } });
    expect(purged.text()).toBe("run purged");
    const none = mount(RunStateCell, { props: { row: { run_id: null, run_status: null, run_outcome: null } } });
    expect(none.text()).toBe("—");
    const done = mount(RunStateCell, { props: { row: { run_id: "r2", run_status: "succeeded", run_outcome: "ok" } } });
    expect(done.text()).toContain("ok");
  });
});
