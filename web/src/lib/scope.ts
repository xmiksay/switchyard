// Mirrors `authz::can_write` for presentation: which write actions the UI offers. The server
// enforces every rule itself; hiding a button is a convenience, never a control.
import type { MeView, ScopeFields } from "@/api";

/** Space: only `admin` until approvals (2c) land. Personal: only the owner — not even an admin. */
export function canWrite(me: MeView | null, item: ScopeFields): boolean {
  if (!me) return false;
  if (item.scope === "space") return me.roles.includes("admin");
  return item.owner_id === me.id;
}

/** Whether `me` may create in the shared space at all. */
export function canWriteSpace(me: MeView | null): boolean {
  return !!me && me.roles.includes("admin");
}

/** A human label for who `me` is: email, then display name, then the id. */
export function displayName(me: MeView): string {
  return me.email ?? me.display_name ?? me.id;
}
