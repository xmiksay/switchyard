// Presentation helpers for the Variables page (Fáze 12). The server enforces every rule itself;
// hiding a button is a convenience, never a control.
import type { MeView, VarView } from "@/api";

/** A space variable is `admin`'s; the personal ones listed are always the caller's own. */
export function mayWriteVar(me: MeView | null, v: Pick<VarView, "scope">): boolean {
  if (!me) return false;
  return v.scope === "space" ? me.roles.includes("admin") : true;
}

/** Who set the value: "you", a shortened user id, or "—" when unknown. */
export function updatedByLabel(me: MeView | null, v: Pick<VarView, "updated_by">): string {
  if (!v.updated_by) return "—";
  if (me && v.updated_by === me.id) return "you";
  return v.updated_by.slice(0, 8);
}
