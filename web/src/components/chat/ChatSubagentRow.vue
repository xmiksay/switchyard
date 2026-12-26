<script setup lang="ts">
// A subagent of the chat (Fáze 8): folded into one line — its name, how many tools it called,
// whether it succeeded — expandable one level to its tool calls and text.
import type { ChatRow } from "@/lib/chat";
import ChatToolRow from "./ChatToolRow.vue";

defineProps<{ row: Extract<ChatRow, { kind: "subagent" }> }>();
</script>

<template>
  <details class="border-l-2 border-read pl-2 text-xs">
    <summary class="cursor-pointer text-ink-dim">
      ▸ Subagent "{{ row.name }}" ({{ row.tools }} tools)
      <span v-if="row.ok === null" class="text-ink-faint">…</span>
      <span v-else-if="row.ok" class="text-ok">✓</span>
      <span v-else class="text-error">✗</span>
    </summary>
    <div class="mt-1 flex flex-col gap-1">
      <template v-for="r in row.rows" :key="r.key">
        <ChatToolRow v-if="r.kind === 'tool'" :row="r" />
        <p v-else class="whitespace-pre-wrap text-ink-dim">{{ r.text }}</p>
      </template>
      <pre v-if="row.output" class="overflow-auto bg-surface-raised p-2 whitespace-pre-wrap">{{ row.output }}</pre>
    </div>
  </details>
</template>
