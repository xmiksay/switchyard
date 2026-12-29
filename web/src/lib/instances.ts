// The instance write body (`InstanceBody`, `deny_unknown_fields`): built field by field, so a
// fetched view's `slug`, `scope`, `owner_id`, `tags`, `broken`, … never reach the server.
import type { InstanceDef } from "@/api";

/** The five writable fields; a blank `bound_origin` is left out (the service's origin). */
export function toInstanceBody(def: InstanceDef): InstanceDef {
  return {
    service: def.service,
    authorization: def.authorization,
    scopes: [...def.scopes],
    audience: def.audience ?? null,
    bound_origin: def.bound_origin || undefined,
  };
}
