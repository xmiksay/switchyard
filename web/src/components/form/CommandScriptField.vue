<script setup lang="ts">
// A command's script (#50): shell lines, edited as text in a code editor, one line per item.
// `modelValue` is only re-derived from the text once the user edits it, so a loaded script saves
// back unchanged. A script with an item that spans lines (a heredoc, a multi-line `if … fi` — the
// server takes them) would come back split into several items, which changes what runs: such a
// script is edited as a list, one item per row, instead.
import { computed, ref, watch } from "vue";
import { hasMultiLineItem, scriptItemProblems, scriptLines, scriptTextProblems, splitItemWarnings } from "@/lib/commandScript";
import CodeEditor from "@/components/code/CodeEditor.vue";
import StringListEditor from "@/components/form/StringListEditor.vue";

const props = defineProps<{ modelValue: string[] }>();
const emit = defineEmits<{ "update:modelValue": [string[]] }>();

const asList = ref(false);
const text = ref("");
// The last value this field emitted: the parent's echo of it is no new script to load.
let emitted: string[] | null = null;
const same = (a: string[], b: string[] | null) => b !== null && a.length === b.length && a.every((l, i) => l === b[i]);

watch(
  () => props.modelValue,
  (script) => {
    if (same(script, emitted)) return;
    asList.value = hasMultiLineItem(script);
    text.value = script.join("\n");
    emitted = null;
  },
  { immediate: true },
);

function onText(value: string): void {
  if (value === text.value) return;
  text.value = value;
  emitted = scriptLines(value);
  emit("update:modelValue", emitted);
}

function onList(value: string[]): void {
  emitted = value;
  emit("update:modelValue", value);
}

const problems = computed(() => (asList.value ? scriptItemProblems(props.modelValue) : scriptTextProblems(text.value)));
// Not refused — `cmd \` alone is valid shell — but almost surely meant to span lines (#50).
const warnings = computed(() => (asList.value ? [] : splitItemWarnings(text.value)));
</script>

<template>
  <div>
    <template v-if="asList">
      <p class="mb-2 text-xs text-partial" role="note">
        A line of this script spans several lines (a heredoc or a multi-line block), so it is edited as a list: one
        script line per row, line breaks inside a row kept.
      </p>
      <StringListEditor :model-value="modelValue" mono multiline placeholder="shell line" @update:model-value="onList" />
    </template>
    <CodeEditor
      v-else
      :model-value="text"
      lang="shell"
      :rows="8"
      label="script"
      placeholder="echo &quot;$name&quot;"
      @update:model-value="onText"
    />
    <div v-if="warnings.length" class="mt-2 border border-partial/40 bg-partial/10 px-3 py-2 text-xs" role="note">
      <p class="mb-1 text-ink-dim">
        Each editor line is one item of the script, run and echoed on its own: a trailing <code>\</code> or a heredoc
        (<code>&lt;&lt;EOF</code>) does not reach the next line.
      </p>
      <ul class="flex flex-col gap-0.5 text-partial">
        <li v-for="w in warnings" :key="w">{{ w }}</li>
      </ul>
    </div>
    <ul v-if="problems.length" class="mt-2 flex flex-col gap-0.5 text-xs text-error">
      <li v-for="p in problems" :key="p">{{ p }}</li>
    </ul>
  </div>
</template>
