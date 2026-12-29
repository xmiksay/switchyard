<script setup lang="ts">
// A recorded free text (a script, a system prompt) with the server's marker, if any (#51): one
// hidden for a secret shows only the badge, a truncated one its kept part and the badge.
import { computed } from "vue";
import { markedText } from "@/lib/runInputs";
import type { InputMarks } from "@/lib/runInputs";
import CodeBlock from "@/components/code/CodeBlock.vue";
import type { CodeLabel } from "@/components/code/CodeBlock.vue";
import InputMarker from "./InputMarker.vue";

/** `at`: the text's JSON pointer in the record, for its `marks`. */
const props = defineProps<{ code: string; lang: CodeLabel; at: string; marks?: InputMarks }>();
const marked = computed(() => markedText(props.code, props.marks, props.at));
</script>

<template>
  <div class="flex flex-col gap-1">
    <InputMarker v-if="marked.marker" :marker="marked.marker" class="self-start" />
    <CodeBlock v-if="marked.text" :code="marked.text" :lang="lang" />
  </div>
</template>
