// A definition form's tags (#53). Tags are not part of the definition (no body carries them), so
// a form saves them with `PUT /api/object_tags` *after* the definition's own save succeeded — on
// the slug just created or updated — and only when they changed.
import { ref } from "vue";
import { ApiError, errorMessage, tagsApi } from "@/api";
import type { TagKind } from "@/api";

export function useFormTags(kind: TagKind) {
  const tags = ref<string[]>([]);
  let initial: string[] = [];

  /** Prefill from the object being edited. */
  function load(view: { tags?: readonly string[] }): void {
    tags.value = [...(view.tags ?? [])];
    initial = [...tags.value];
  }

  /** After the definition's save; a failure throws an `ApiError` saying the definition was saved. */
  async function save(key: string): Promise<void> {
    const next = [...tags.value].sort();
    if (next.join("\n") === [...initial].sort().join("\n")) return;
    try {
      initial = (await tagsApi.assign(kind, key, next)).tags;
    } catch (e) {
      throw new ApiError(e instanceof ApiError ? e.status : 0, [`saved, but its tags were not: ${errorMessage(e)}`]);
    }
  }

  return { tags, load, save };
}
