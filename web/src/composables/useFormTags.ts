// A definition form's tags (#53). Tags are not part of the definition (no body carries them), so
// a form saves them with `PUT /api/object_tags` *after* the definition's own save succeeded — on
// the slug just created or updated — and only when they changed.
import { ref } from "vue";
import { useRoute, useRouter } from "vue-router";
import { ApiError, errorMessage, errorMessages, tagsApi } from "@/api";
import type { TagKind } from "@/api";

/**
 * A create whose tags failed hands its error and unsaved tags to the edit form it moved to. The
 * edit view is a fresh component (`RouterView` is keyed by path), so this lives at module level.
 * It is a one-shot handoff, like `lib/editor/marks`: every form takes it in setup, and only the one
 * at the path it was handed to keeps it — so a failed load there, or a navigation elsewhere,
 * never leaves a stale error for a later visit.
 */
let handed: { path: string; tags: string[]; errors: string[] } | null = null;

function takeHanded(path: string): { tags: string[]; errors: string[] } | null {
  const h = handed;
  handed = null;
  return h && h.path === path ? h : null;
}

/** Call in a form's setup, before any `await`: it takes the handoff for the current route. */
export function useFormTags(kind: TagKind) {
  const router = useRouter();
  let mine = takeHanded(useRoute().path);
  const tags = ref<string[]>([]);
  let initial: string[] = [];

  /**
   * Prefill from the object being edited. Answers the errors a failed tag save right after its
   * create carried over (and restores the tags that save did not store), once, else `[]`.
   */
  function load(view: { tags?: readonly string[] }): string[] {
    initial = [...(view.tags ?? [])];
    const h = mine;
    mine = null;
    tags.value = h ? [...h.tags] : [...initial];
    return h?.errors ?? [];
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
      handed = { path: to.edit, tags: [...tags.value], errors: errorMessages(e) };
      await router.replace(to.edit);
      return;
    }
    await router.push(to.done);
  }

  return { tags, load, finish };
}
