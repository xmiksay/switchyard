// `POST/GET /api/tokens`, `DELETE /api/tokens/{id}` — self-serve MCP access tokens. Mirrors
// whatever route the server side of this chunk lands under `src/server/api/tokens.rs`.
import { api } from "./client";
import type { ReadOpts } from "./client";
import type { TokenCreateRequest, TokenCreateResponse, TokenView } from "./types_runs_tokens";

export const tokensApi = {
  list: (scope: "space" | "personal" = "personal", opts?: ReadOpts): Promise<TokenView[]> =>
    api.get(scope === "space" ? "/api/tokens?scope=space" : "/api/tokens", opts),
  create: (body: TokenCreateRequest): Promise<TokenCreateResponse> => api.post("/api/tokens", body),
  revoke: (id: string): Promise<void> => api.delete(`/api/tokens/${encodeURIComponent(id)}`),
};
