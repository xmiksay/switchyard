<script setup lang="ts">
// Read-only source (a Rune script, shell lines, a prompt): highlighted, copyable, collapsed when
// long. A script's source is untrusted content in the sense `pack::mod`'s doc means — this only
// colours it.
import { computed, ref } from "vue";
import { useClipboard } from "@/composables/useClipboard";
import type { CodeLang } from "@/lib/highlight";
import HighlightedPre from "./HighlightedPre.vue";

/** The label shown; the grammar follows from it. */
export type CodeLabel = "rune" | "shell" | "yaml" | "json" | "markdown" | "text";

const GRAMMAR: Record<CodeLabel, CodeLang> = {
  rune: "rust",
  shell: "bash",
  yaml: "yaml",
  json: "json",
  markdown: "markdown",
  text: "text",
};

// `label`: shown instead of the language (a run output block's stream). `error`: the block holds a
// failure (a failed tool call's output) and is framed as one.
const props = withDefaults(
  defineProps<{ code: string; lang?: CodeLabel; collapseAfterLines?: number; label?: string; error?: boolean }>(),
  { lang: "rune", collapseAfterLines: 24, label: undefined, error: false },
);

const segments = computed(() => [{ text: props.code, lang: GRAMMAR[props.lang] }]);
const lineCount = computed(() => props.code.split("\n").length);
const expanded = ref(false);
const { copied, copy: copyText } = useClipboard();
</script>

<template>
  <div class="relative border" :class="error ? 'border-error/60 bg-error/5' : 'border-border bg-surface'">
    <div class="flex items-center justify-between border-b px-2 py-1" :class="error ? 'border-error/40' : 'border-border'">
      <span class="text-[10px] tracking-[0.15em] uppercase" :class="error ? 'text-error' : 'text-ink-faint'">{{ label ?? lang }}</span>
      <button
        type="button"
        class="text-[10px] tracking-wide text-ink-dim uppercase hover:text-read"
        @click="copyText(code)"
      >
        {{ copied ? "copied" : "copy" }}
      </button>
    </div>
    <HighlightedPre
      :segments="segments"
      :class="!expanded && lineCount > collapseAfterLines ? 'max-h-80 overflow-y-hidden' : ''"
    />
    <button
      v-if="lineCount > collapseAfterLines"
      type="button"
      class="w-full border-t border-border py-1 text-[10px] tracking-wide text-ink-dim uppercase hover:text-read"
      @click="expanded = !expanded"
    >
      {{ expanded ? "collapse" : `show all ${lineCount} lines` }}
    </button>
  </div>
</template>
