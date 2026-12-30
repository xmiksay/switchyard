// `POST/GET /api/tokens`, `DELETE /api/tokens/{id}` — self-serve MCP access tokens. Mirrors
// whatever route the server side of this chunk lands under `src/server/api/tokens.rs`.
import { api } from "./client";
import { listing } from "./pages";
import type { TokenCreateRequest, TokenCreateResponse, TokenView } from "./types_runs_tokens";

export const tokensApi = {
  /** The caller's own tokens. */
  personal: listing<TokenView>("/api/tokens", { scope: "personal" }),
  /** The space system tokens (admin). */
  space: listing<TokenView>("/api/tokens", { scope: "space" }),
  create: (body: TokenCreateRequest): Promise<TokenCreateResponse> => api.post("/api/tokens", body),
  revoke: (id: string): Promise<void> => api.delete(`/api/tokens/${encodeURIComponent(id)}`),
};
