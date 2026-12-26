// One call of `run` at a time: a call while one is in flight gets that one's promise. For polls
// that append what they read — two overlapping reads from the same seq would append it twice.
export function singleFlight(run: () => Promise<void>): () => Promise<void> {
  let inFlight: Promise<void> | null = null;
  return () => {
    inFlight ??= run().finally(() => (inFlight = null));
    return inFlight;
  };
}
