import { describe, expect, it } from "vitest";
import { ApiError } from "@/api";
import type { MeView, StatePartitionView } from "@/api";
import { choiceTtl, entryRoute, isStale, MAX_TTL_MS, partitionLabel, sortFromQuery, ttlMs } from "./state";

const me = { id: "11111111-aaaa-bbbb-cccc-000000000000" } as MeView;
const draft = (author?: string): StatePartitionView => ({
  partition: "draft:v1",
  kind: "draft",
  keys: 2,
  writable: false,
  version_id: "v1",
  object_kind: "script",
  slug: "sync-crm",
  author,
});

describe("state helpers", () => {
  it("label a draft layer by the object it drafts and its author", () => {
    expect(partitionLabel(draft(me.id), me)).toBe("draft · script sync-crm · by you");
    expect(partitionLabel(draft("22222222-ffff-0000-0000-000000000000"), me)).toBe("draft · script sync-crm · by 22222222");
    expect(partitionLabel(draft(), me)).toBe("draft · script sync-crm");
    expect(partitionLabel({ partition: "space", kind: "space", keys: 0, writable: true }, me)).toBe("space");
    expect(partitionLabel({ partition: "personal", kind: "personal", keys: 0, writable: true }, null)).toBe("personal (yours)");
  });

  it("turn a TTL into milliseconds within the server's range", () => {
    expect(ttlMs("90", "s")).toEqual({ ms: 90_000 });
    expect(ttlMs("1.5", "h")).toEqual({ ms: 5_400_000 });
    expect(ttlMs("0", "min")).toHaveProperty("error");
    expect(ttlMs("", "d")).toHaveProperty("error");
    expect(ttlMs("abc", "d")).toHaveProperty("error");
    expect(ttlMs(String(MAX_TTL_MS / 86_400_000 + 1), "d")).toHaveProperty("error");
    expect(choiceTtl({ expires: false, amount: "x", unit: "s" })).toEqual({ ttl: null });
    expect(choiceTtl({ expires: true, amount: "2", unit: "min" })).toEqual({ ttl: 120_000 });
  });

  it("read the sort from the query, defaults left out of the request", () => {
    expect(sortFromQuery({})).toEqual({ sort: "namespace", order: "asc", params: {} });
    expect(sortFromQuery({ sort: "updated_at", order: "desc" })).toEqual({
      sort: "updated_at",
      order: "desc",
      params: { sort: "updated_at", order: "desc" },
    });
    expect(sortFromQuery({ sort: "value", order: "sideways" })).toEqual({ sort: "namespace", order: "asc", params: {} });
  });

  it("address an entry by query parameters, free text encoded", () => {
    expect(entryRoute({ partition: "draft:v1", namespace: "a b", key: "k&=/" })).toBe("/state/entry?partition=draft%3Av1&namespace=a+b&key=k%26%3D%2F");
  });

  it("know a stale write by its 409", () => {
    expect(isStale(new ApiError(409, ["changed"]))).toBe(true);
    expect(isStale(new ApiError(422, ["bad"]))).toBe(false);
    expect(isStale(new Error("x"))).toBe(false);
  });
});
