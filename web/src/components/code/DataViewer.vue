<script setup lang="ts">
// Structured data (a run's args and value, a snapshot, a schema, a plan): YAML by default so a
// multi-line string reads as written, JSON one click away — the choice is remembered
// (useDataFormat). Copy as JSON is always there. Purely presentational: whatever the server
// masked stays masked.
import { computed, ref } from "vue";
import { useClipboard } from "@/composables/useClipboard";
import { useDataFormat } from "@/composables/useDataFormat";
import { toYamlSegments } from "@/lib/yaml";
import { prettyJson } from "@/lib/lineDiff";
import HighlightedPre from "./HighlightedPre.vue";
import FormatToggle from "./FormatToggle.vue";

const props = withDefaults(defineProps<{ value: unknown; collapseAfterLines?: number; nullLabel?: string }>(), {
  collapseAfterLines: 24,
  nullLabel: "null",
});

const { format } = useDataFormat();

const json = computed(() => (props.value === null || props.value === undefined ? null : prettyJson(props.value)));
const segments = computed(() =>
  json.value === null ? [] : format.value === "json" ? [{ text: json.value, lang: "json" as const }] : toYamlSegments(props.value),
);
const text = computed(() => segments.value.map((s) => s.text).join(""));
const lineCount = computed(() => text.value.split("\n").length);
const expanded = ref(false);
const { copied, copy } = useClipboard();
const copiedWhat = ref<"text" | "json">("text");

function copyAs(what: "text" | "json"): void {
  copiedWhat.value = what;
  void copy(what === "json" ? (json.value ?? "") : text.value);
}

const actionClass = "text-[10px] tracking-wide text-ink-dim uppercase hover:text-read";
</script>

<template>
  <div v-if="json === null" class="text-xs text-ink-faint italic">{{ nullLabel }}</div>
  <div v-else class="relative border border-border bg-surface">
    <div class="flex items-center justify-between border-b border-border px-2 py-1">
      <FormatToggle />
      <div class="flex gap-3">
        <button type="button" :class="actionClass" @click="copyAs('text')">
          {{ copied && copiedWhat === "text" ? "copied" : "copy" }}
        </button>
        <button v-if="format === 'yaml'" type="button" :class="actionClass" @click="copyAs('json')">
          {{ copied && copiedWhat === "json" ? "copied" : "copy json" }}
        </button>
      </div>
    </div>
    <HighlightedPre
      :segments="segments"
      :class="!expanded && lineCount > collapseAfterLines ? 'max-h-64 overflow-y-hidden' : ''"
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
