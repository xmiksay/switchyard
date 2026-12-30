<script setup lang="ts">
// The run-level `errors[]` envelope — one row per failed batch item, keyed by its input index,
// then the run's own failure (no index: its script's error, a job's verdict, a cancel, the
// watchdog). Not `DataTable`: these rows aren't a navigation target, so this skips its
// hover/click affordance rather than wire an unused `rowClick` that would make the rows look
// clickable.
import { computed } from "vue";
import type { RunErrorEntry } from "@/api";

const props = defineProps<{ errors: RunErrorEntry[] }>();

const rows = computed(() =>
  props.errors.map((e, i) =>
    "error" in e
      ? { key: `item-${e.index}`, index: String(e.index), name: e.name, kind: e.error.kind, message: e.error.message }
      : { key: `run-${i}`, index: "—", name: "run", kind: e.kind ?? "", message: e.message },
  ),
);
</script>

<template>
  <div class="overflow-x-auto border border-border">
    <table class="w-full border-collapse text-left text-sm">
      <thead>
        <tr class="border-b border-border bg-surface-raised">
          <th class="w-16 px-3 py-2 text-[11px] font-medium tracking-[0.1em] text-ink-faint uppercase">index</th>
          <th class="px-3 py-2 text-[11px] font-medium tracking-[0.1em] text-ink-faint uppercase">item</th>
          <th class="w-32 px-3 py-2 text-[11px] font-medium tracking-[0.1em] text-ink-faint uppercase">kind</th>
          <th class="px-3 py-2 text-[11px] font-medium tracking-[0.1em] text-ink-faint uppercase">error</th>
        </tr>
      </thead>
      <tbody>
        <tr v-for="r in rows" :key="r.key" class="border-b border-border last:border-b-0">
          <td class="px-3 py-2 align-top font-mono text-xs text-ink-dim">{{ r.index }}</td>
          <td class="px-3 py-2 align-top font-mono text-xs text-ink">{{ r.name }}</td>
          <td class="px-3 py-2 align-top">
            <span class="font-mono text-[11px] tracking-wide text-error uppercase">{{ r.kind }}</span>
          </td>
          <td class="px-3 py-2 align-top text-xs text-error">{{ r.message }}</td>
        </tr>
      </tbody>
    </table>
  </div>
</template>
