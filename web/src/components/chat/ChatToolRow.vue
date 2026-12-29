<script setup lang="ts">
// One tool call of the chat (Fáze 8): a single line, expandable to its input and output.
import { computed } from "vue";
import { toolInputSegments, toolOutputView } from "@/lib/chat";
import type { ToolRow } from "@/lib/chat";
import HighlightedPre from "@/components/code/HighlightedPre.vue";
import CodeBlock from "@/components/code/CodeBlock.vue";

const props = defineProps<{ row: ToolRow }>();
const input = computed(() => toolInputSegments(props.row.input));
const output = computed(() => (props.row.output === null ? null : toolOutputView(props.row.output)));
</script>

<template>
  <details class="border-l-2 border-border pl-2 text-xs">
    <summary class="cursor-pointer font-mono text-ink-dim">
      {{ row.name }}
      <span v-if="!row.done" class="text-ink-faint">…</span>
      <span v-else-if="row.isError" class="text-error">✗</span>
      <span v-else class="text-ok">✓</span>
    </summary>
    <HighlightedPre :segments="input" class="mt-1 bg-surface-raised whitespace-pre-wrap" />
    <CodeBlock
      v-if="output"
      class="mt-1"
      :code="output.code"
      :lang="output.lang"
      :error="row.isError"
      :label="`${row.isError ? 'error' : 'output'} · ${output.lang}`"
    />
  </details>
</template>
