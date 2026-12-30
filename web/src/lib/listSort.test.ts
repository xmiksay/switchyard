import { describe, expect, it } from "vitest";
import { sortFromQuery, sortQuery, type SortSpec } from "./listSort";

const spec: SortSpec<"at" | "name"> = { sorts: ["at", "name"], sort: "at", order: "desc" };

describe("list sort", () => {
  it("reads the query, defaults and malformed values as the default, left out of the request", () => {
    expect(sortFromQuery({}, spec)).toEqual({ sort: "at", order: "desc", params: {} });
    expect(sortFromQuery({ sort: "name", order: "asc" }, spec)).toEqual({ sort: "name", order: "asc", params: { sort: "name", order: "asc" } });
    expect(sortFromQuery({ sort: "value", order: "sideways" }, spec)).toEqual({ sort: "at", order: "desc", params: {} });
    expect(sortFromQuery({ sort: ["name", "at"] }, spec).sort).toBe("name");
  });

  it("writes a new sort without the offset, keeping the other keys", () => {
    expect(sortQuery({ q: "x", offset: "50", sort: "name" }, { sort: "at", order: "asc" }, spec)).toEqual({ q: "x", order: "asc" });
    expect(sortQuery({}, { sort: "name", order: "desc" }, spec)).toEqual({ sort: "name" });
  });
});
