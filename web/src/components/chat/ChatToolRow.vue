<script setup lang="ts">
// One tool call of the chat (Fáze 8): a single line, expandable to its input and output.
import type { ToolRow } from "@/lib/chat";

defineProps<{ row: ToolRow }>();
</script>

<template>
  <details class="border-l-2 border-border pl-2 text-xs">
    <summary class="cursor-pointer font-mono text-ink-dim">
      {{ row.name }}
      <span v-if="!row.done" class="text-ink-faint">…</span>
      <span v-else-if="row.isError" class="text-error">✗</span>
      <span v-else class="text-ok">✓</span>
    </summary>
    <pre class="mt-1 overflow-auto bg-surface-raised p-2 whitespace-pre-wrap">{{ row.input }}</pre>
    <pre v-if="row.output !== null" class="mt-1 overflow-auto bg-surface-raised p-2 whitespace-pre-wrap" :class="row.isError ? 'text-error' : ''">{{ row.output }}</pre>
  </details>
</template>
