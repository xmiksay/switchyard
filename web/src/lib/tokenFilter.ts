// The filter of a token list (#53) — the personal table and the space panel share it.
import type { TokenView } from "@/api";
import type { FacetDef } from "./listFilter";
import { fieldFacet } from "./facets";
import { tokenState } from "./tone";

export function tokenFilterOptions(tag: FacetDef<TokenView>) {
  return {
    text: (t: TokenView) => [t.label, t.token_prefix, ...t.endpoints],
    facets: [
      tag,
      fieldFacet<TokenView>("state", "state", (t) => tokenState(t.revoked_at, t.expires_at)),
      fieldFacet<TokenView>("reach", "reach", (t) => (t.control_plane ? "control plane" : "tools only")),
    ],
  };
}
