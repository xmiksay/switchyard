// The tag store (#53): every tag `{slug, name, description, color}`, cached like every list and
// shared by the chips, the pickers, the list filters and the Tags page. Writes are admin-only and
// apply at once (not versioned); a write invalidates every list, since a deleted tag leaves the
// objects carrying it.
import { computed } from "vue";
import { defineStore } from "pinia";
import { tagsApi } from "@/api";
import type { Tag, TagBody } from "@/api";
import { invalidateLists } from "@/lib/freshness";
import { cachedList } from "./cachedList";

export const useTagsStore = defineStore("tags", () => {
  const { items, loaded, loading, error, fetchList, ensure } = cachedList<Tag>("tags", (o) => tagsApi.list(o));

  const bySlug = computed(() => new Map(items.value.map((t) => [t.slug, t])));

  /** The store's tags among `slugs`, in their order; a slug the store does not hold is hidden. */
  function known(slugs: readonly string[] | undefined): Tag[] {
    const map = bySlug.value;
    return (slugs ?? []).flatMap((s) => {
      const t = map.get(s);
      return t ? [t] : [];
    });
  }

  async function create(slug: string, body: TagBody): Promise<Tag> {
    const tag = await tagsApi.create(slug, body);
    invalidateLists();
    return tag;
  }

  async function update(slug: string, body: TagBody): Promise<Tag> {
    const tag = await tagsApi.update(slug, body);
    invalidateLists();
    return tag;
  }

  async function remove(slug: string): Promise<void> {
    await tagsApi.remove(slug);
    invalidateLists();
  }

  return { items, loaded, loading, error, fetchList, bySlug, ensure, known, create, update, remove };
});
