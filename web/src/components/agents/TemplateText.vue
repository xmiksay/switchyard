<script setup lang="ts">
// A prompt template as written, multi-line, its `{{param}}` placeholders highlighted (#51).
import { computed } from "vue";
import { templateParts } from "@/lib/paramForm";

const props = defineProps<{ text: string }>();
const parts = computed(() => templateParts(props.text));
</script>

<template>
  <pre class="overflow-x-auto border border-border bg-surface p-2 text-xs leading-relaxed whitespace-pre-wrap text-ink"><template
    v-for="(p, i) in parts"
    :key="i"
  ><span v-if="p.placeholder" class="bg-read/10 text-read" data-placeholder>{{ p.text }}</span><template v-else>{{ p.text }}</template></template></pre>
</template>
