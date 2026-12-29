import { beforeEach, describe, expect, it, vi } from "vitest";
import { ApiError, tagsApi } from "@/api";
import { useFormTags } from "./useFormTags";

const router = { push: vi.fn(), replace: vi.fn() };
vi.mock("vue-router", () => ({ useRouter: () => router }));

describe("useFormTags", () => {
  beforeEach(() => {
    vi.restoreAllMocks();
    router.push.mockReset();
    router.replace.mockReset();
  });

  it("a tag failure right after a create moves to the edit route and carries the error and tags", async () => {
    vi.spyOn(tagsApi, "assign").mockRejectedValue(new ApiError(422, ["unknown tag: nope"]));
    const create = useFormTags("script");
    create.tags.value = ["nope"];
    await create.finish("s1", { created: true, done: "/scripts/s1", edit: "/scripts/s1/edit" });
    expect(router.replace).toHaveBeenCalledWith("/scripts/s1/edit");
    expect(router.push).not.toHaveBeenCalled();

    // The edit form is a fresh component: it gets the error and the unsaved tags, once.
    const edit = useFormTags("script");
    expect(edit.load({ slug: "s1", tags: [] })).toEqual(["saved, but its tags were not: unknown tag: nope"]);
    expect(edit.tags.value).toEqual(["nope"]);
    const again = useFormTags("script");
    expect(again.load({ slug: "s1", tags: [] })).toEqual([]);
    expect(again.tags.value).toEqual([]);
  });

  it("the carried error belongs to its kind and slug only", async () => {
    vi.spyOn(tagsApi, "assign").mockRejectedValue(new ApiError(500, ["boom"]));
    const create = useFormTags("command");
    create.tags.value = ["x"];
    await create.finish("c1", { created: true, done: "/commands/c1", edit: "/commands/c1/edit" });
    expect(useFormTags("script").load({ slug: "c1", tags: ["y"] })).toEqual([]);
    expect(useFormTags("command").load({ slug: "c2", tags: [] })).toEqual([]);
    expect(useFormTags("command").load({ slug: "c1", tags: [] })).toHaveLength(1);
  });

  it("an edit's tag failure throws and stays on the form", async () => {
    vi.spyOn(tagsApi, "assign").mockRejectedValue(new ApiError(500, ["boom"]));
    const edit = useFormTags("script");
    edit.load({ slug: "s2", tags: [] });
    edit.tags.value = ["a"];
    await expect(edit.finish("s2", { created: false, done: "/scripts/s2", edit: "/scripts/s2/edit" })).rejects.toThrow(
      "saved, but its tags were not: boom",
    );
    expect(router.replace).not.toHaveBeenCalled();
    expect(router.push).not.toHaveBeenCalled();
  });

  it("saves changed tags and goes on; unchanged tags send nothing", async () => {
    const assign = vi.spyOn(tagsApi, "assign").mockResolvedValue({ tags: ["a", "b"] });
    const form = useFormTags("script");
    form.load({ slug: "s3", tags: ["b", "a"] });
    await form.finish("s3", { created: false, done: "/scripts/s3", edit: "/scripts/s3/edit" });
    expect(assign).not.toHaveBeenCalled();
    form.tags.value = ["c"];
    await form.finish("s3", { created: true, done: "/scripts/s3", edit: "/scripts/s3/edit" });
    expect(assign).toHaveBeenCalledWith("script", "s3", ["c"]);
    expect(router.push).toHaveBeenCalledWith("/scripts/s3");
  });
});
