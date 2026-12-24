// Mirrors `authz` for presentation: which actions the UI offers. The server enforces every rule
// itself; hiding a button is a convenience, never a control.
import type { MeView, ScopeFields } from "@/api";

function hasAny(me: MeView | null, roles: MeView["roles"]): boolean {
  return !!me && roles.some((r) => me.roles.includes(r));
}

/**
 * Space: `editor` or `admin` — the write proposes a draft (roadmap 2c). Personal: only the owner —
 * not even an admin.
 */
export function canWrite(me: MeView | null, item: ScopeFields): boolean {
  if (!me) return false;
  if (item.scope === "space") return hasAny(me, ["editor", "admin"]);
  return item.owner_id === me.id;
}

/** External apps, authorizations and credentials: space `admin` only; personal: the owner. */
export function canWriteCredentials(me: MeView | null, item: ScopeFields): boolean {
  if (!me) return false;
  if (item.scope === "space") return hasAny(me, ["admin"]);
  return item.owner_id === me.id;
}

/** Whether `me` may propose drafts in the shared space at all. */
export function canWriteSpace(me: MeView | null): boolean {
  return hasAny(me, ["editor", "admin"]);
}

/** Approving or rejecting a change set: `approver` or `admin`, in the UI only. */
export function canApprove(me: MeView | null): boolean {
  return hasAny(me, ["approver", "admin"]);
}

/** Discarding a change set (drafts are shared): anyone who writes or approves the space. */
export function canDiscard(me: MeView | null): boolean {
  return hasAny(me, ["editor", "approver", "admin"]);
}

/** A human label for who `me` is: email, then display name, then the id. */
export function displayName(me: MeView): string {
  return me.email ?? me.display_name ?? me.id;
}
