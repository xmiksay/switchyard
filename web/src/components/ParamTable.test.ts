// @vitest-environment jsdom
import { mount } from "@vue/test-utils";
import { describe, expect, it } from "vitest";
import type { PackParam } from "@/api";
import ParamTable from "./ParamTable.vue";

const param = (name: string, position: number, extra: Partial<PackParam>): PackParam => ({
  name,
  location: "query",
  type: "string",
  required: false,
  position,
  ...extra,
});

describe("ParamTable", () => {
  it("shows the fixed value over the default, a multi-line string and a map as written", () => {
    const w = mount(ParamTable, {
      props: {
        params: [
          param("a", 0, { fixed: null, default: "d" }),
          param("b", 1, { default: "line 1\nline 2" }),
          param("c", 2, { fixed: { a: 1, list: ["p", "q"] } }),
          param("d", 3, {}),
        ],
      },
    });
    const cells = w.findAll("tbody tr").map((r) => r.findAll("td")[5]!);
    // A fixed null is fixed, not "no fixed value".
    expect(cells[0]!.text()).toBe("null");
    expect(cells[1]!.find("pre").text()).toBe("line 1\nline 2");
    expect(cells[2]!.find("pre").text()).toBe("a: 1\nlist:\n  - p\n  - q");
    expect(cells[3]!.text()).toBe("—");
  });
});
