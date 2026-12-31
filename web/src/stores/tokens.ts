// The token writes (mint, revoke). The lists are paged views of their own (`TokensListView`,
// `SpaceTokensPanel`, #64), refreshed by the `invalidateLists` each write makes (the expiry report too, #77). `create`'s
// response carries the plaintext (`token`), which is deliberately never part of any state here.
import { defineStore } from "pinia";
import { tokensApi } from "@/api";
import type { TokenCreateRequest, TokenCreateResponse } from "@/api";
import { invalidateLists } from "@/lib/freshness";

export const useTokensStore = defineStore("tokens", () => {
  /**
   * Throws `ApiError` on failure — same contract as `createResourceStore`'s writes, so the form
   * owns its own submit/error state. Returns the full response (plaintext included) to the
   * caller, the only holder of the token until its reveal screen is dismissed.
   */
  async function create(body: TokenCreateRequest): Promise<TokenCreateResponse> {
    const created = await tokensApi.create(body);
    invalidateLists("write", { expiry: true });
    return created;
  }

  async function revoke(id: string): Promise<void> {
    await tokensApi.revoke(id);
    invalidateLists("write", { expiry: true });
  }

  return { create, revoke };
});
