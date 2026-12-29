// The structured-data viewer's YAML/JSON choice (#50), remembered per browser. Storage may be
// missing or throw (private mode, blocked site data): the viewer then just starts at YAML.
import { readonly, ref } from "vue";

export type DataFormat = "yaml" | "json";

const KEY = "sy.dataFormat";

function load(): DataFormat {
  try {
    return localStorage.getItem(KEY) === "json" ? "json" : "yaml";
  } catch {
    return "yaml";
  }
}

const format = ref<DataFormat>(load());

/** The current choice, without subscribing a component to it. */
export function readDataFormat(): DataFormat {
  return format.value;
}

export function setDataFormat(next: DataFormat): void {
  format.value = next;
  try {
    localStorage.setItem(KEY, next);
  } catch {
    // Not remembered past this page load; the choice still applies now.
  }
}

export function useDataFormat() {
  return { format: readonly(format), setFormat: setDataFormat };
}
