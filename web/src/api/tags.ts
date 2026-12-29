// The tag store (#53): `/api/tags` (every member reads, only admin writes, not versioned) and
// `PUT /api/object_tags/{kind}/{key}`, the one way to tag an object — at once, never a draft.
import { api } from "./client";
import type { ReadOpts } from "./client";
import type { Tag, TagKind } from "./types";

const path = (slug: string) => `/api/tags/${encodeURIComponent(slug)}`;

/** A tag's editable fields. An update merges: an omitted field stays, `null` clears it (`name`
 * back to the slug, `description` empty, `color` the default). */
export interface TagBody {
  name?: string | null;
  description?: string | null;
  color?: string | null;
}

export const tagsApi = {
  list: (opts?: ReadOpts): Promise<Tag[]> => api.get("/api/tags", opts),
  get: (slug: string): Promise<Tag> => api.get(path(slug)),
  create: (slug: string, body: TagBody): Promise<Tag> => api.post("/api/tags", { slug, ...body }),
  /** A merge (see `TagBody`); the slug is immutable. */
  update: (slug: string, body: TagBody): Promise<Tag> => api.put(path(slug), body),
  remove: (slug: string): Promise<void> => api.delete(path(slug)),
  /** Replaces the object's tags; unknown slugs are dropped. Answers what it carries now. */
  assign: (kind: TagKind, key: string, tags: string[]): Promise<{ tags: string[] }> =>
    api.put(`/api/object_tags/${kind}/${encodeURIComponent(key)}`, { tags }),
};
