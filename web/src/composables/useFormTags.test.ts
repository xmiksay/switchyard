import { beforeEach, describe, expect, it, vi } from "vitest";
import { ApiError, tagsApi } from "@/api";
import { useFormTags } from "./useFormTags";

const router = { push: vi.fn(), replace: vi.fn() };
const route = { path: "/" };
vi.mock("vue-router", () => ({ useRouter: () => router, useRoute: () => route }));

/** A form mounted at `path` (its setup reads the route). */
const formAt = (path: string, kind: Parameters<typeof useFormTags>[0] = "script") => {
  route.path = path;
  return useFormTags(kind);
};

describe("useFormTags", () => {
  beforeEach(() => {
    vi.restoreAllMocks();
    router.push.mockReset();
    router.replace.mockReset();
    route.path = "/";
  });

  it("a tag failure right after a create moves to the edit route and carries the error and tags", async () => {
    vi.spyOn(tagsApi, "assign").mockRejectedValue(new ApiError(422, ["unknown tag: nope"]));
    const create = formAt("/scripts/new");
    create.tags.value = ["nope"];
    await create.finish("s1", { created: true, done: "/scripts/s1", edit: "/scripts/s1/edit" });
    expect(router.replace).toHaveBeenCalledWith("/scripts/s1/edit");
    expect(router.push).not.toHaveBeenCalled();

    // The edit form is a fresh component: it gets the error and the unsaved tags, once.
    const edit = formAt("/scripts/s1/edit");
    expect(edit.load({ tags: [] })).toEqual(["saved, but its tags were not: unknown tag: nope"]);
    expect(edit.tags.value).toEqual(["nope"]);
    expect(edit.load({ tags: [] })).toEqual([]); // a reload of the same form
    expect(edit.tags.value).toEqual([]);
    const again = formAt("/scripts/s1/edit");
    expect(again.load({ tags: [] })).toEqual([]);
    expect(again.tags.value).toEqual([]);
  });

  it("the handoff belongs to the edit route it was handed to only", async () => {
    vi.spyOn(tagsApi, "assign").mockRejectedValue(new ApiError(500, ["boom"]));
    const create = formAt("/commands/new", "command");
    create.tags.value = ["x"];
    await create.finish("c1", { created: true, done: "/commands/c1", edit: "/commands/c1/edit" });
    expect(formAt("/commands/c1/edit", "command").load({ tags: [] })).toHaveLength(1);
    await create.finish("c1", { created: true, done: "/commands/c1", edit: "/commands/c1/edit" });
    expect(formAt("/commands/c2/edit", "command").load({ tags: [] })).toEqual([]);
  });

  it("is one-shot: taken in setup, so a failed load or a navigation elsewhere leaves nothing stale", async () => {
    vi.spyOn(tagsApi, "assign").mockRejectedValue(new ApiError(422, ["unknown tag: nope"]));
    const create = formAt("/scripts/new");
    create.tags.value = ["nope"];
    await create.finish("s4", { created: true, done: "/scripts/s4", edit: "/scripts/s4/edit" });
    formAt("/scripts/s4/edit"); // its fetchOne fails: `load` never runs
    const later = formAt("/scripts/s4/edit");
    expect(later.load({ tags: ["t"] })).toEqual([]);
    expect(later.tags.value).toEqual(["t"]);

    await create.finish("s4", { created: true, done: "/scripts/s4", edit: "/scripts/s4/edit" });
    formAt("/runs"); // the user went elsewhere first
    const back = formAt("/scripts/s4/edit");
    expect(back.load({ tags: [] })).toEqual([]);
  });

  it("an edit's tag failure throws and stays on the form", async () => {
    vi.spyOn(tagsApi, "assign").mockRejectedValue(new ApiError(500, ["boom"]));
    const edit = formAt("/scripts/x/edit");
    edit.load({ tags: [] });
    edit.tags.value = ["a"];
    await expect(edit.finish("s2", { created: false, done: "/scripts/s2", edit: "/scripts/s2/edit" })).rejects.toThrow(
      "saved, but its tags were not: boom",
    );
    expect(router.replace).not.toHaveBeenCalled();
    expect(router.push).not.toHaveBeenCalled();
  });

  it("saves changed tags and goes on; unchanged tags send nothing", async () => {
    const assign = vi.spyOn(tagsApi, "assign").mockResolvedValue({ tags: ["a", "b"] });
    const form = formAt("/scripts/x/edit");
    form.load({ tags: ["b", "a"] });
    await form.finish("s3", { created: false, done: "/scripts/s3", edit: "/scripts/s3/edit" });
    expect(assign).not.toHaveBeenCalled();
    form.tags.value = ["c"];
    await form.finish("s3", { created: true, done: "/scripts/s3", edit: "/scripts/s3/edit" });
    expect(assign).toHaveBeenCalledWith("script", "s3", ["c"]);
    expect(router.push).toHaveBeenCalledWith("/scripts/s3");
  });
});
