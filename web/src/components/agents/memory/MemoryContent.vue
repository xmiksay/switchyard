<script setup lang="ts">
// A memory's text. One merged from concurrent runs shows its merge plainly: the marker lines
// stand out, the stored half and the run's half each in its own tone — a writer resolves it by
// editing both halves into one and saving (which clears the flag).
import { computed } from "vue";
import CodeBlock from "@/components/code/CodeBlock.vue";
import { conflictLines, hasConflictMarkers, type ConflictPart } from "@/lib/memory";

const props = defineProps<{ content: string }>();
const merged = computed(() => hasConflictMarkers(props.content));
const lines = computed(() => conflictLines(props.content));

const PART_CLASS: Record<ConflictPart, string> = {
  plain: "text-ink",
  marker: "bg-error/15 font-semibold text-error",
  stored: "bg-read/10 text-ink",
  incoming: "bg-write/10 text-ink",
};
</script>

<template>
  <div v-if="merged" data-test="merged">
    <p class="mb-2 text-xs text-ink-dim">
      Merged from concurrent writes: <span class="bg-read/10 px-1">the stored text</span> above
      <code>=======</code>, <span class="bg-write/10 px-1">a run's</span> below it. Edit them into one and save.
    </p>
    <pre class="overflow-x-auto border border-border font-mono text-xs leading-5"><span
        v-for="(line, i) in lines"
        :key="i"
        class="block px-2"
        :class="PART_CLASS[line.part]"
        :data-part="line.part"
      >{{ line.text || " " }}</span></pre>
  </div>
  <CodeBlock v-else :code="content" lang="markdown" label="memory" />
</template>
