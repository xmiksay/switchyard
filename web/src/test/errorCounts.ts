// Tests of the Errors badges: a `GET /api/errors/count` answer with every kind present, as the
// server sends it — the kinds given, the rest at zero.
import type { ErrorBadgeKind, ErrorCounts, ErrorKindCount } from "@/api";
import { noErrors } from "@/lib/errors";

export function errorCounts(state = 0, events = 0, kinds: Partial<Record<ErrorBadgeKind, ErrorKindCount>> = {}): ErrorCounts {
  return { kinds: { ...noErrors().kinds, ...kinds }, state, events };
}
