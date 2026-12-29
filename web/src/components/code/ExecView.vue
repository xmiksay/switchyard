<script setup lang="ts">
// A run's `exec` (what its process did on a runner): stdout, stderr and an agent's final text as
// text, everything else as data (#50). Masking happened on the server; this only lays it out.
import { computed } from "vue";
import { splitExec } from "@/lib/runExec";
import CodeBlock from "./CodeBlock.vue";
import DataViewer from "./DataViewer.vue";

const props = defineProps<{ exec: Record<string, unknown> }>();

const parts = computed(() => splitExec(props.exec));
const truncated = computed(() => (props.exec.truncated ?? {}) as { stdout?: boolean; stderr?: boolean });
const labelClass = "mb-1 text-[10px] tracking-[0.15em] text-ink-faint uppercase";
</script>

<template>
  <div class="flex flex-col gap-3">
    <div v-if="parts.agentText">
      <div :class="labelClass">agent's final text</div>
      <DataViewer v-if="'json' in parts.agentText" :value="parts.agentText.json" />
      <CodeBlock v-else :code="parts.agentText.text" lang="markdown" />
    </div>
    <div v-if="parts.stdout !== null">
      <div :class="labelClass">stdout<span v-if="truncated.stdout"> · truncated</span></div>
      <CodeBlock :code="parts.stdout" lang="text" />
    </div>
    <div v-if="parts.stderr !== null">
      <div :class="labelClass">stderr<span v-if="truncated.stderr"> · truncated</span></div>
      <CodeBlock :code="parts.stderr" lang="text" />
    </div>
    <DataViewer :value="parts.rest" />
  </div>
</template>
