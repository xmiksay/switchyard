// Store tests: a read "from a mounted view" — run inside an effect scope (a component's, in the
// app) so the cached value it fetches is held (`stores/cachedValue`). `stop()` is the unmount.
import { effectScope } from "vue";

export function mountedScope() {
  const scope = effectScope();
  return {
    run: <T>(read: () => T): T => scope.run(read) as T,
    stop: () => scope.stop(),
  };
}

/** `read` from a view that stays mounted for the rest of the test. */
export function held<T>(read: () => T): T {
  return mountedScope().run(read);
}
