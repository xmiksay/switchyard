<script setup lang="ts">
// A `<pre>` of text in highlighting segments: plain at once, highlighted once the grammars load
// (lib/highlight.ts). The HTML comes from highlight.js, which escapes the text it is given.
import { ref, watch } from "vue";
import { escapeHtml, highlightSegments } from "@/lib/highlight";
import type { CodeLang } from "@/lib/highlight";

const props = defineProps<{ segments: { text: string; lang: CodeLang }[] }>();

// Highlighting a multi-megabyte upstream body would stall the page for colour nobody needs.
const MAX_HIGHLIGHT_CHARS = 200_000;

const html = ref<string | null>(null);
let generation = 0;
let shown: string | null = null;

watch(
  () => props.segments,
  async (segments) => {
    // A poll that re-reads the same data hands in equal segments: keep the highlighted HTML
    // rather than flash back to plain text.
    const key = segments.map((s) => `${s.lang}\u0000${s.text}`).join("\u0001");
    if (key === shown) return;
    shown = key;
    const mine = ++generation;
    html.value = null;
    if (segments.reduce((n, s) => n + s.text.length, 0) > MAX_HIGHLIGHT_CHARS) return;
    try {
      const out = await highlightSegments(segments);
      if (mine === generation) html.value = out;
    } catch {
      // Grammars failed to load: the plain text stays.
    }
  },
  { immediate: true },
);

function plain(): string {
  return escapeHtml(props.segments.map((s) => s.text).join(""));
}
</script>

<template>
  <!-- eslint-disable-next-line vue/no-v-html -- escaped by highlight.js / escapeHtml -->
  <pre class="code-view overflow-x-auto p-2 text-xs leading-relaxed text-ink" v-html="html ?? plain()" />
</template>
