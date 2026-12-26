<script setup lang="ts">
// An agent run's chat (Fáze 8): messages, the assistant's text, tool calls as one-line rows,
// subagents folded by `parent_tool_use_id`, a separator at each turn's end (`lib/chat`).
import { computed } from "vue";
import type { ChatItem } from "@/api";
import { groupChat } from "@/lib/chat";
import { formatCost } from "@/lib/agents";
import ChatToolRow from "./ChatToolRow.vue";
import ChatSubagentRow from "./ChatSubagentRow.vue";

const props = defineProps<{ items: ChatItem[] }>();
const rows = computed(() => groupChat(props.items));
</script>

<template>
  <div class="flex flex-col gap-2">
    <p v-if="!rows.length" class="text-xs text-ink-faint">nothing yet</p>
    <template v-for="r in rows" :key="r.key">
      <div v-if="r.kind === 'user'" class="self-end max-w-[80%] border border-border-strong bg-surface-raised p-2 text-sm">
        <div class="mb-1 text-[10px] tracking-wide text-ink-faint uppercase">
          {{ r.author.kind === "script" ? `script ${r.author.script ?? ""}` : "user" }} · #{{ r.seq }}
        </div>
        <p class="whitespace-pre-wrap">{{ r.text }}</p>
      </div>
      <p v-else-if="r.kind === 'text'" class="whitespace-pre-wrap text-sm">{{ r.text }}</p>
      <ChatToolRow v-else-if="r.kind === 'tool'" :row="r" />
      <ChatSubagentRow v-else-if="r.kind === 'subagent'" :row="r" />
      <div v-else-if="r.kind === 'turn'" class="flex items-center gap-2 text-[10px] tracking-wide text-ink-faint uppercase">
        <span class="h-px flex-1 bg-border" />
        turn {{ r.turn }}<span v-if="r.isError" class="text-error">{{ r.subtype }}</span> · {{ formatCost(r.costUsd) }}
        <span class="h-px flex-1 bg-border" />
      </div>
      <p v-else-if="r.kind === 'system'" class="text-[10px] text-ink-faint">
        {{ r.model }} · Claude Code {{ r.cliVersion }}
        <span v-if="r.mcpFailed.length" class="text-error">· not connected: {{ r.mcpFailed.join(", ") }}</span>
      </p>
    </template>
  </div>
</template>
