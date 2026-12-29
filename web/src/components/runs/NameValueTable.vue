<script setup lang="ts">
// `name = value` rows of a run's inputs (#51): its params and its environment. A value is shown
// exactly as the server recorded it — a masked variable stays `***`; a non-string as JSON.
import { computed } from "vue";

const props = defineProps<{ entries: Record<string, unknown>; empty: string }>();
const rows = computed(() =>
  Object.entries(props.entries).map(([name, v]) => ({ name, value: typeof v === "string" ? v : JSON.stringify(v) })),
);
</script>

<template>
  <p v-if="rows.length === 0" class="text-xs text-ink-faint italic">{{ empty }}</p>
  <table v-else class="w-full border-collapse border border-border text-left font-mono text-xs">
    <tbody>
      <tr v-for="r in rows" :key="r.name" class="border-b border-border last:border-b-0">
        <td class="w-1/3 px-2 py-1 align-top text-ink-dim">{{ r.name }}</td>
        <td class="px-2 py-1 break-all whitespace-pre-wrap text-ink" data-value>{{ r.value }}</td>
      </tr>
    </tbody>
  </table>
</template>
