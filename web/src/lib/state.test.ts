import { describe, expect, it } from "vitest";
import { ApiError } from "@/api";
import type { MeView, StateEntry, StatePartitionView } from "@/api";
import { choiceTtl, exactValueText, valueContent, valueEditText, entryRoute, isGone, isStale, MAX_TTL_MS, noTtl, partitionLabel, partitionName, sameTtl, STATE_SORT, stateSortLabel, ttlFromExpiry, ttlMs } from "./state";
import { sortFromQuery, sortQuery } from "./listSort";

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
    expect(ttlMs(String(MAX_TTL_MS / 86_400_000 + 1), "d")).toEqual({ error: "TTL must be at most 100 years" });
    expect(ttlMs("0.0001", "s")).toEqual({ error: "TTL must be at least 1 millisecond" });
    expect(ttlMs("0.001", "s")).toEqual({ ms: 1 });
    expect(choiceTtl({ expires: false, amount: "x", unit: "s" })).toEqual({ ttl: null });
    expect(choiceTtl({ expires: true, amount: "2", unit: "min" })).toEqual({ ttl: 120_000 });
  });

  it("read and write the sort through the shared list sort, defaults left out", () => {
    expect(sortFromQuery({}, STATE_SORT)).toEqual({ sort: "namespace", order: "asc", params: {} });
    expect(sortFromQuery({ sort: "updated_at", order: "desc" }, STATE_SORT)).toEqual({
      sort: "updated_at",
      order: "desc",
      params: { sort: "updated_at", order: "desc" },
    });
    expect(sortFromQuery({ sort: "value", order: "sideways" }, STATE_SORT)).toEqual({ sort: "namespace", order: "asc", params: {} });
    expect(sortQuery({ partition: "personal", offset: "50" }, { sort: "namespace", order: "desc" }, STATE_SORT)).toEqual({ partition: "personal", order: "desc" });
    expect(stateSortLabel("updated_at")).toBe("updated");
  });

  it("address an entry by query parameters, free text encoded", () => {
    expect(entryRoute({ partition: "draft:v1", namespace: "a b", key: "k&=/" })).toBe("/state/entry?partition=draft%3Av1&namespace=a+b&key=k%26%3D%2F");
  });

  it("know a stale write by its 409", () => {
    expect(isStale(new ApiError(409, ["changed"]))).toBe(true);
    expect(isStale(new ApiError(422, ["bad"]))).toBe(false);
    expect(isStale(new Error("x"))).toBe(false);
  });

  it("prefill an expiry form from what remains, in the largest unit that holds it closely", () => {
    const now = Date.parse("2026-01-01T00:00:00Z");
    const at = (ms: number) => new Date(now + ms).toISOString();
    expect(ttlFromExpiry(null, now)).toEqual(noTtl());
    expect(ttlFromExpiry(at(30 * 86_400_000 - 5_000), now)).toEqual({ expires: true, amount: "30", unit: "d" });
    expect(ttlFromExpiry(at(90 * 60_000), now)).toEqual({ expires: true, amount: "90", unit: "min" });
    expect(ttlFromExpiry(at(2 * 3_600_000 + 30_000), now)).toEqual({ expires: true, amount: "2", unit: "h" });
    expect(ttlFromExpiry(at(-5_000), now)).toEqual({ expires: true, amount: "1", unit: "s" });
    expect(sameTtl(noTtl(), { expires: false, amount: "7", unit: "d" })).toBe(true);
    expect(sameTtl({ expires: true, amount: "2", unit: "h" }, { expires: true, amount: " 2", unit: "h" })).toBe(true);
    expect(sameTtl({ expires: true, amount: "2", unit: "h" }, { expires: true, amount: "2", unit: "d" })).toBe(false);
  });

  it("name an entry's partition and know a gone one by its 404", () => {
    expect(partitionName("space")).toBe("space");
    expect(partitionName("personal")).toBe("personal (yours)");
    expect(partitionName("draft:0123456789abcdef")).toBe("draft layer · 01234567");
    expect(isGone(new ApiError(404, ["not found"]))).toBe(true);
    expect(isGone(new ApiError(409, ["changed"]))).toBe(false);
  });

  it("keep a value exact when a JS number would round it", () => {
    const BIG = "12345678901234567891";
    const entry = (value_json: string): StateEntry => ({
      partition: "space",
      namespace: "n",
      key: "k",
      mode: "value",
      version: 1,
      expires_at: null,
      updated_at: "2026-01-01T00:00:00Z",
      inherited: false,
      writable: true,
      value: JSON.parse(value_json) as unknown,
      value_json,
    });
    expect(exactValueText(entry(`{"id":${BIG}}`))).toBe(`{\n  "id": ${BIG}\n}`);
    expect(valueEditText(entry(`{"id":${BIG}}`))).toBe(`{\n  "id": ${BIG}\n}`);
    expect(exactValueText(entry('{"id":7}'))).toBeNull();
    expect(valueContent(` {"id": ${BIG}}\n`)).toEqual({ value_json: `{"id": ${BIG}}` });
    expect(valueContent("id: 7")).toEqual({ value: { id: 7 } });
    expect(valueContent("1e999")).toHaveProperty("error");
    expect(valueContent("")).toHaveProperty("error");
  });

  it("refuses integers the server or YAML would not keep exact", () => {
    const BIG = "12345678901234567891";
    expect(valueContent("18446744073709551615")).toEqual({ value_json: "18446744073709551615" });
    expect(valueContent("-9223372036854775808")).toEqual({ value_json: "-9223372036854775808" });
    expect(valueContent('{"id": 18446744073709551616}')).toEqual({
      error: "value: 18446744073709551616 is outside the 64-bit integer range and would not be stored exactly",
    });
    expect(valueContent("[-9223372036854775809]")).toHaveProperty("error");
    expect(valueContent(`id: ${BIG}`)).toEqual({ error: "value: an integer beyond 2^53 would be rounded in YAML; enter the value as JSON" });
    expect(valueContent(`id: "${BIG}"`)).toEqual({ value: { id: BIG } });
    expect(valueContent("ids:\n  - 9007199254740991")).toEqual({ value: { ids: [9007199254740991] } });
  });
});
