<script setup lang="ts">
// `name = value` rows of a run's inputs (#51): its params and its environment. A value is shown
// exactly as the server recorded it — a masked variable stays `***`; a non-string as JSON. An
// environment value (`at`: its JSON pointer in the record) may carry the server's marker
// (`lib/runInputs::markedText`); params never do.
import { computed } from "vue";
import { markedText, pointer } from "@/lib/runInputs";
import type { InputMarks } from "@/lib/runInputs";
import InputMarker from "./InputMarker.vue";

const props = defineProps<{ entries: Record<string, unknown>; empty: string; at?: string; marks?: InputMarks }>();
const rows = computed(() =>
  Object.entries(props.entries).map(([name, v]) =>
    typeof v === "string" && props.at !== undefined
      ? { name, ...markedText(v, props.marks, props.at + pointer(name), true) }
      : { name, text: typeof v === "string" ? v : JSON.stringify(v), marker: null },
  ),
);
</script>

<template>
  <p v-if="rows.length === 0" class="text-xs text-ink-faint italic">{{ empty }}</p>
  <table v-else class="w-full border-collapse border border-border text-left font-mono text-xs">
    <tbody>
      <tr v-for="r in rows" :key="r.name" class="border-b border-border last:border-b-0">
        <td class="w-1/3 px-2 py-1 align-top text-ink-dim">{{ r.name }}</td>
        <td class="px-2 py-1 break-all whitespace-pre-wrap text-ink" data-value>{{ r.text }}<InputMarker v-if="r.marker" :marker="r.marker" :class="r.text ? 'ml-2' : ''" /></td>
      </tr>
    </tbody>
  </table>
</template>
