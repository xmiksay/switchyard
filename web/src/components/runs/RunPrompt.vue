<script setup lang="ts">
// An agent run's recorded prompt (#51) with the param values highlighted where they were
// substituted (`lib/runInputs::promptParts`: only when the run's own template reproduces it),
// else as plain markdown.
import { computed } from "vue";
import { markedText, promptParts } from "@/lib/runInputs";
import type { InputMarks } from "@/lib/runInputs";
import CodeBlock from "@/components/code/CodeBlock.vue";
import InputMarker from "./InputMarker.vue";

const props = defineProps<{
  prompt: string;
  template: string | null;
  vars: Record<string, unknown>;
  skill: string | null;
  marks?: InputMarks;
}>();
const marked = computed(() => markedText(props.prompt, props.marks, "/prompt"));
const parts = computed(() => (marked.value.marker ? [] : promptParts(props.prompt, props.template, props.vars, props.skill)));
</script>

<template>
  <div class="flex flex-col gap-1">
    <InputMarker v-if="marked.marker" :marker="marked.marker" class="self-start" />
    <pre
      v-if="parts.length > 1"
      class="overflow-x-auto border border-border bg-surface p-2 text-xs leading-relaxed whitespace-pre-wrap text-ink"
      data-prompt
    ><template v-for="(p, i) in parts" :key="i"><mark
      v-if="p.param"
      class="bg-read/10 text-read"
      :title="`param ${p.param}`"
      :data-param="p.param"
    >{{ p.text }}</mark><template v-else>{{ p.text }}</template></template></pre>
    <CodeBlock v-else-if="marked.text" :code="marked.text" lang="markdown" />
  </div>
</template>
