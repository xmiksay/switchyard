// One call of `run` at a time, for polls that append what they read — two overlapping reads from
// the same seq would append it twice. A call while one is in flight gets that one's promise and
// runs `run` once more after it settles: a final read must see what was written after the
// in-flight one asked.
export function singleFlight(run: () => Promise<void>): () => Promise<void> {
  let inFlight: Promise<void> | null = null;
  let again = false;
  return () => {
    if (inFlight) {
      again = true;
      return inFlight;
    }
    inFlight = (async () => {
      do {
        again = false;
        await run();
      } while (again);
    })().finally(() => (inFlight = null));
    return inFlight;
  };
}
