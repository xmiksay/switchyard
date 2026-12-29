// Reads of cached store values (`stores/cachedValue`) that the calling component holds whenever
// they happen. A fetch holds its value only for the effect scope active when it is called: a
// component's setup or the synchronous part of a lifecycle hook. One after an `await`, in a watch
// callback or in an event handler runs outside it — call `useHeldReads()` in setup and wrap such a
// read in what it returns. Once the component unmounted, a wrapped read is skipped.
import { getCurrentScope } from "vue";

export function useHeldReads(): (read: () => Promise<void>) => Promise<void> {
  const scope = getCurrentScope();
  return (read) => {
    if (!scope) return read();
    return scope.active ? (scope.run(read) ?? Promise.resolve()) : Promise.resolve();
  };
}
