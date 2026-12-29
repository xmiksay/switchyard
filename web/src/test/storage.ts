// An in-memory `Storage` for tests. Stubbed as the global `localStorage`, it makes a test
// independent of the runtime: a Node with its own (flag-gated, often undefined) `localStorage`
// global shadows jsdom's.
export function memoryStorage(): Storage {
  const m = new Map<string, string>();
  return {
    getItem: (k: string) => m.get(k) ?? null,
    setItem: (k: string, v: string) => void m.set(k, String(v)),
    removeItem: (k: string) => void m.delete(k),
    clear: () => m.clear(),
    key: (i: number) => [...m.keys()][i] ?? null,
    get length() {
      return m.size;
    },
  };
}

/** A `Storage` whose every access throws, like a browser with site data blocked. */
export function throwingStorage(): Storage {
  const fail = () => {
    throw new Error("denied");
  };
  return { getItem: fail, setItem: fail, removeItem: fail, clear: fail, key: fail, length: 0 };
}
