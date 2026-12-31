import { describe, expect, it } from "vitest";
import { DEFAULT_LIMIT, MAX_LIMIT } from "@/api/pages";
import { listFacet } from "./facets";
import { listEnum, listOpen, listSort } from "./listMeta";

describe("listMeta (the server's list contracts, #80)", () => {
  it("reads enums, open facets, sorts and the page limits from the generated contract", () => {
    expect(listEnum("agents", "mode")).toEqual(["oneshot", "session"]);
    expect(listEnum("agents", "model")).toBeNull();
    expect(listSort("errors/events")).toEqual({ sorts: ["at"], sort: "at", order: "desc" });
    expect([DEFAULT_LIMIT, MAX_LIMIT]).toEqual([50, 500]);
  });
  it("makes an enum facet offer its values and an open one ask the facet route", () => {
    expect(listFacet("api_calls", "access").options?.()).toEqual(["read", "write"]);
    expect(listFacet("api_calls", "method")).toMatchObject({ key: "method", label: "method", open: true });
  });
  it("takes open from open_facets, not from a null enum (state's partition is a picker)", () => {
    expect(listOpen("state", "namespace")).toBe(true);
    expect(listEnum("state", "partition")).toBeNull();
    expect(listOpen("state", "partition")).toBe(false);
    expect(listFacet("state", "partition").open).toBeUndefined();
    expect(listFacet("state", "partition").options?.()).toEqual([]);
  });
});
