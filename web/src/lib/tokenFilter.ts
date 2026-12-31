// The facets of a token list (#53) — the personal table and the space panel share them.
import type { TokenView } from "@/api";
import type { FacetDef } from "./listFilter";
import { listFacet } from "./facets";

export function tokenFacets(tag: FacetDef<TokenView>): FacetDef<TokenView>[] {
  return [tag, listFacet("tokens", "state"), listFacet("tokens", "reach")];
}
