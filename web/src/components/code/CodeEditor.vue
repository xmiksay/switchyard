<script setup lang="ts">
// A code editor field (#50): CodeMirror 6 — line numbers, highlighting, Tab indentation, a YAML/
// JSON field's parse errors marked — loaded lazily, so the main bundle never carries it. Until it
// arrives (or if it fails to load, or under vitest's jsdom) the same value is edited in a plain
// textarea, which is also what a component test types into. A form reports a field's parse error
// itself on submit; the editor's lint marker is the only one shown while typing.
import { onBeforeUnmount, onMounted, ref, watch } from "vue";
import { textareaClass } from "@/lib/formStyle";
import type { EditorLang } from "@/lib/editor/lang";
import type { EditorHandle } from "@/lib/editor/codemirror";
import type { EditorMark } from "@/lib/editor/marks";

const props = withDefaults(
  defineProps<{
    modelValue: string;
    lang: EditorLang;
    rows?: number;
    placeholder?: string;
    label?: string;
    /** Errors from outside the editor (a script test's failure), shown on their lines. */
    marks?: EditorMark[];
  }>(),
  { rows: 8, placeholder: undefined, label: undefined, marks: () => [] },
);
const emit = defineEmits<{ "update:modelValue": [string] }>();

const host = ref<HTMLDivElement | null>(null);
const ready = ref(false);
let editor: EditorHandle | null = null;
let gone = false;

onMounted(async () => {
  if (import.meta.env.MODE === "test") return;
  try {
    const { mountEditor } = await import("@/lib/editor/codemirror");
    if (gone || !host.value) return;
    const handle = await mountEditor(host.value, {
      doc: props.modelValue,
      lang: props.lang,
      minLines: props.rows,
      placeholder: props.placeholder,
      label: props.label,
      onChange: (v) => emit("update:modelValue", v),
    });
    if (gone) {
      handle.destroy();
      return;
    }
    // A value set while the chunk loaded (a form filled from a fetch) reached only the textarea.
    handle.setValue(props.modelValue);
    if (props.marks.length) handle.setMarks(props.marks);
    editor = handle;
    ready.value = true;
  } catch {
    // The chunk failed to load: the textarea keeps working.
  }
});
onBeforeUnmount(() => {
  gone = true;
  editor?.destroy();
});
watch(
  () => props.modelValue,
  (v) => editor?.setValue(v),
);
watch(
  () => props.marks,
  (m) => editor?.setMarks(m),
);
</script>

<template>
  <div>
    <textarea
      v-show="!ready"
      :value="modelValue"
      :rows="rows"
      :placeholder="placeholder"
      :aria-label="label"
      spellcheck="false"
      :class="textareaClass + ' font-mono'"
      @input="emit('update:modelValue', ($event.target as HTMLTextAreaElement).value)"
    />
    <div v-show="ready" ref="host" />
  </div>
</template>
