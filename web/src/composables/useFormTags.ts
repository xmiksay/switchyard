// A definition form's tags (#53). Tags are not part of the definition (no body carries them), so
// a form saves them with `PUT /api/object_tags` *after* the definition's own save succeeded — on
// the slug just created or updated — and only when they changed.
import { ref } from "vue";
import { useRouter } from "vue-router";
import { ApiError, errorMessage, errorMessages, tagsApi } from "@/api";
import type { TagKind } from "@/api";

/**
 * A create whose tags failed hands its error and unsaved tags to the edit form it moved to. The
 * edit view is a fresh component (`RouterView` is keyed by path), so this lives at module level,
 * keyed by kind and slug, and is taken (deleted) by that form's `load`.
 */
const carried = new Map<string, { tags: string[]; errors: string[] }>();

export function useFormTags(kind: TagKind) {
  const router = useRouter();
  const tags = ref<string[]>([]);
  let initial: string[] = [];

  /**
   * Prefill from the object being edited. Answers the errors a failed tag save right after its
   * create carried over (and restores the tags that save did not store), else `[]`.
   */
  function load(view: { slug: string; tags?: readonly string[] }): string[] {
    initial = [...(view.tags ?? [])];
    const key = `${kind}/${view.slug}`;
    const handed = carried.get(key);
    carried.delete(key);
    tags.value = handed ? [...handed.tags] : [...initial];
    return handed?.errors ?? [];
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

  /**
   * After the definition's own save on `key`: save the tags, then go to `to.done`. When the tags
   * fail right after a create, the definition exists already and a second create would answer
   * 409, so the form moves to its edit route (`to.edit`) and shows the error there. An edit's
   * tag failure throws as `save` does, leaving the form where it is.
   */
  async function finish(key: string, to: { created: boolean; done: string; edit: string }): Promise<void> {
    try {
      await save(key);
    } catch (e) {
      if (!to.created) throw e;
      carried.set(`${kind}/${key}`, { tags: [...tags.value], errors: errorMessages(e) });
      await router.replace(to.edit);
      return;
    }
    await router.push(to.done);
  }

  return { tags, load, finish };
}
