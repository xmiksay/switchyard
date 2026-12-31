// A run's `errors` as a list. Usually the `errors[]` envelope (`runtime::recorder::errors_json`),
// but a run ended by the server outside its body — a lost or revoked runner — records one bare
// run-level object instead; both read as the same rows.
import type { RunErrorEntry, RunLevelError } from "@/api";

export function runErrorList(errors: RunErrorEntry[] | RunLevelError | null | undefined): RunErrorEntry[] {
  if (Array.isArray(errors)) return errors;
  return errors && typeof errors === "object" ? [errors] : [];
}
