// Shared shape behind every slug-addressed definition store (services, instances, authorizations, external apps, api_calls,
// scripts, endpoints): a cached list plus per-slug detail fetch/upsert. Extracted once five stores
// turned out to need the identical loading/error/cache dance — see `stores/services.ts` etc. for
// the thin instantiations. The list is `cachedList`'s: fresh on every view's mount and when the
// tab comes back, and every successful write invalidates every cached list (a space write re-pins
// dependents; save-and-apply materializes a whole change set).
import { computed, ref } from "vue";
import { defineStore } from "pinia";
import { errorMessage } from "@/api";
import type { Creatable, ReadOpts, ScopeKind, WriteOpts } from "@/api";
import { invalidateLists } from "@/lib/freshness";
import { cachedList } from "./cachedList";

export interface SlugResourceApi<T> {
  list(opts?: ReadOpts): Promise<T[]>;
  get(slug: string): Promise<T>;
}

/** The write half — every definition store's API module already shapes up as this. */
export interface WritableResourceApi<T, D> extends SlugResourceApi<T> {
  /** `scope` picks where a new definition goes; updates never change it. */
  create(slug: string, def: Creatable<D>, opts?: WriteOpts): Promise<T>;
  update(slug: string, def: D, opts?: WriteOpts): Promise<T>;
  remove(slug: string, opts?: WriteOpts): Promise<void>;
}

function upsert<T extends { slug: string }>(list: T[], item: T): T[] {
  const idx = list.findIndex((i) => i.slug === item.slug);
  return idx >= 0 ? list.map((existing, i) => (i === idx ? item : existing)) : [...list, item];
}

export interface ResourceStoreOptions<T, X> {
  /** Its writes may move the expiry report (`authorizations`, #77): they refresh it too. */
  expiry?: boolean;
  /** Kind-specific actions; `written` applies one's answer to the list and invalidates. */
  extend?: (ctx: { written: (item: T | null, opts?: WriteOpts) => void }) => X;
}

/**
 * Builds a Pinia store definition for one slug-addressed resource. Called once per resource at
 * module scope (each call site passes its own store id), which is the standard way to generate
 * several distinct stores from one factory.
 *
 * Create/update/remove intentionally do not catch `ApiError` themselves — a write form needs the
 * *shape* of a validation failure (`ApiError.messages`, plural) to show every problem at once,
 * which a store-level string would collapse. The caller (the form) owns its own submit/error UI
 * state; this store only owns the resulting cache mutation once a write actually succeeds.
 */
export function createResourceStore<T extends { slug: string; scope?: ScopeKind }, D, X extends object = object>(
  id: string,
  resource: WritableResourceApi<T, D>,
  options: ResourceStoreOptions<T, X> = {},
) {
  return defineStore(id, () => {
    const { items, loaded, loading, error, fetchList, mutate, patch } = cachedList<T>(id, (o) => resource.list(o));

    const detailLoading = ref(false);
    const detailError = ref<string | null>(null);

    /** Always hits the network — a direct navigation to a detail URL can't rely on the list cache. */
    async function fetchOne(slug: string): Promise<T | null> {
      detailLoading.value = true;
      detailError.value = null;
      try {
        const item = await resource.get(slug);
        // `patch`, not `mutate`: a list read in flight is as fresh as this one and goes on.
        patch((list) => upsert(list, item));
        return item;
      } catch (e) {
        detailError.value = errorMessage(e);
        return null;
      } finally {
        detailLoading.value = false;
      }
    }

    function bySlug(slug: string) {
      return computed(() => items.value.find((i) => i.slug === slug) ?? null);
    }

    /** A successful write: its server copy (if any) into the list, then every list it may have
     * moved. A save-and-apply may approve an authorization draft in its set, so it moves the
     * expiry report whatever the kind. */
    function written(item: T | null, opts?: WriteOpts): void {
      if (item) mutate((list) => upsert(list, item));
      invalidateLists("write", { expiry: options.expiry || !!opts?.apply });
    }

    /** Throws `ApiError` on failure — see this factory's own doc for why that's deliberate. */
    async function create(slug: string, def: Creatable<D>, opts?: WriteOpts): Promise<T> {
      const item = await resource.create(slug, def, opts);
      written(item, opts);
      return item;
    }

    async function update(slug: string, def: D, opts?: WriteOpts): Promise<T> {
      const item = await resource.update(slug, def, opts);
      written(item, opts);
      return item;
    }

    /** A space delete without `apply` only proposes a tombstone: the live object (an endpoint's
     * plan too) stays until approval, and the refresh shows it pending `deleted`. */
    async function remove(slug: string, opts?: WriteOpts): Promise<void> {
      const proposal = !opts?.apply && items.value.find((i) => i.slug === slug)?.scope === "space";
      await resource.remove(slug, opts);
      if (!proposal) mutate((list) => list.filter((i) => i.slug !== slug));
      written(null, opts);
    }

    return {
      items,
      loaded,
      loading,
      error,
      detailLoading,
      detailError,
      fetchList,
      fetchOne,
      bySlug,
      create,
      update,
      remove,
      ...(options.extend?.({ written }) ?? ({} as X)),
    };
  });
}
