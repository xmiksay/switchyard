// `GET /api/tags` — the flat tag vocabulary. Read-only and small enough that a plain list cache
// (no per-slug detail, tags have no detail view) is all this needs.
import { defineStore } from "pinia";
import { tagsApi } from "@/api";
import { cachedList } from "./cachedList";

export const useTagsStore = defineStore("tags", () => {
  const { items, loaded, loading, error, fetchList } = cachedList<string>("tags", () => tagsApi.list());
  return { items, loaded, loading, error, fetchList };
});
