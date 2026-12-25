<script setup lang="ts">
// The child runs of a run (a nested endpoint's tool, a script's `endpoint()` calls) — each one a
// run of its own, with its own calls; the tree is walked by following these links.
import type { RunSummaryView } from "@/api";
import StatusPill from "@/components/StatusPill.vue";
import { runTone } from "@/lib/tone";
import { formatDateTime } from "@/lib/format";

defineProps<{ runs: RunSummaryView[] }>();
</script>

<template>
  <ul class="flex flex-col gap-1.5">
    <li v-for="child in runs" :key="child.id" class="flex items-center gap-3 text-sm">
      <StatusPill :label="child.status" :tone="runTone(child.status, child.outcome)" />
      <RouterLink :to="`/runs/${child.id}`" class="font-mono text-xs text-read hover:underline">
        {{ child.endpoint_slug ?? child.channel }} · {{ child.tool_name }}
      </RouterLink>
      <span class="text-[11px] text-ink-faint">{{ child.channel }} · {{ formatDateTime(child.created_at) }}</span>
    </li>
  </ul>
</template>
