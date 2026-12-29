<script setup lang="ts">
// What an agent is given (#51): its prompt template and system prompt as written (placeholders
// highlighted), tool rules, permission mode, model and effort, subagents and the param table —
// readable without opening the edit form.
import { computed } from "vue";
import type { AgentView } from "@/api";
import FieldRow from "@/components/FieldRow.vue";
import TemplateText from "./TemplateText.vue";
import AgentParamsTable from "./AgentParamsTable.vue";

const props = defineProps<{ agent: AgentView }>();
const subagents = computed(() => Object.entries(props.agent.subagents ?? {}));
</script>

<template>
  <dl>
    <FieldRow label="model">
      <span class="font-mono text-xs">{{ agent.model }}</span>
      <span class="ml-2 text-xs text-ink-dim">effort {{ agent.effort ?? "default" }}</span>
    </FieldRow>
    <FieldRow label="permission mode"><span class="font-mono text-xs">{{ agent.permission_mode ?? "default" }}</span></FieldRow>
    <FieldRow label="allowed tools">
      <ul v-if="agent.allowed_tools?.length" class="font-mono text-xs">
        <li v-for="t in agent.allowed_tools" :key="t">{{ t }}</li>
      </ul>
      <span v-else class="text-xs text-ink-faint">— (the mode decides)</span>
    </FieldRow>
    <FieldRow label="disallowed tools">
      <ul v-if="agent.disallowed_tools?.length" class="font-mono text-xs">
        <li v-for="t in agent.disallowed_tools" :key="t">{{ t }}</li>
      </ul>
      <span v-else class="text-xs text-ink-faint">—</span>
    </FieldRow>
    <FieldRow v-if="agent.system_prompt" label="system prompt"><TemplateText :text="agent.system_prompt" /></FieldRow>
    <FieldRow label="prompt template"><TemplateText :text="agent.prompt_template" /></FieldRow>
    <FieldRow label="params"><AgentParamsTable :params="agent.params" /></FieldRow>
    <FieldRow v-if="subagents.length" label="subagents">
      <div class="flex flex-col gap-3">
        <div v-for="[name, sub] in subagents" :key="name" class="flex flex-col gap-1">
          <div class="text-xs">
            <span class="font-mono text-ink">{{ name }}</span>
            <span v-if="sub.model" class="ml-2 font-mono text-ink-dim">{{ sub.model }}</span>
            <span class="ml-2 text-ink-dim">{{ sub.description }}</span>
          </div>
          <div v-if="sub.tools?.length" class="font-mono text-[11px] text-ink-faint">tools: {{ sub.tools.join(", ") }}</div>
          <TemplateText :text="sub.prompt" />
        </div>
      </div>
    </FieldRow>
  </dl>
</template>
