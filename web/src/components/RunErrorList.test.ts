// @vitest-environment jsdom
import { mount } from "@vue/test-utils";
import { describe, expect, it } from "vitest";
import RunErrorList from "./RunErrorList.vue";

describe("RunErrorList", () => {
  it("lists the failed items, then the run's own failure", () => {
    const w = mount(RunErrorList, {
      props: {
        errors: [
          { index: 0, name: "get", error: { kind: "http_status", message: "upstream 500" } },
          { kind: "runtime", message: "Runtime: gave up" },
          { kind: null, message: "exit 1" },
        ],
      },
    });
    const rows = w.findAll("tbody tr").map((tr) => tr.findAll("td").map((td) => td.text()));
    expect(rows).toEqual([
      ["0", "get", "http_status", "upstream 500"],
      ["—", "run", "runtime", "Runtime: gave up"],
      ["—", "run", "", "exit 1"],
    ]);
  });
});
