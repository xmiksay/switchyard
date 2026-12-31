// The runner writes (register, revoke, delete). The list is a paged view of its own
// (`RunnersView`, #64), refreshed by the `invalidateLists` each write makes — the expiry report
// too (#77): a runner's token expires. `create`'s response carries the plaintext token, which is
// deliberately never part of any state here.
import { defineStore } from "pinia";
import { runnersApi } from "@/api";
import type { RunnerRegistered, ScopeKind } from "@/api";
import { invalidateLists } from "@/lib/freshness";

const written = () => invalidateLists("write", { expiry: true });

export const useRunnersStore = defineStore("runners", () => {
  /** Throws `ApiError`; the caller alone holds the token until its reveal is dismissed. */
  async function create(body: { name: string; scope: ScopeKind; labels: string[] }): Promise<RunnerRegistered> {
    const registered = await runnersApi.create(body);
    written();
    return registered;
  }

  async function revoke(id: string): Promise<void> {
    await runnersApi.revoke(id);
    written();
  }

  async function remove(id: string): Promise<void> {
    await runnersApi.remove(id);
    written();
  }

  return { create, revoke, remove };
});
