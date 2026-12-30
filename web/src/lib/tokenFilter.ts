// The facets of a token list (#53) — the personal table and the space panel share them.
import type { TokenView } from "@/api";
import type { FacetDef } from "./listFilter";
import { enumFacet } from "./facets";

export function tokenFacets(tag: FacetDef<TokenView>): FacetDef<TokenView>[] {
  return [
    tag,
    enumFacet<TokenView>("state", "state", ["live", "expired", "revoked"]),
    enumFacet<TokenView>("reach", "reach", ["control plane", "tools only"]),
  ];
}
