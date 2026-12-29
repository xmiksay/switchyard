<script setup lang="ts">
// A code editor field (#50): CodeMirror 6 — line numbers, highlighting, Tab indentation, a YAML/
// JSON field's parse errors marked — loaded lazily, so the main bundle never carries it. Until it
// arrives (or if it fails to load, or under vitest's jsdom) the same value is edited in a plain
// textarea, which is also what a component test types into.
import { computed, onBeforeUnmount, onMounted, ref, shallowRef, watch } from "vue";
import { textareaClass } from "@/lib/formStyle";
import type { EditorLang } from "@/lib/editor/lang";
import type { parseStructured } from "@/lib/structured";
import type { EditorHandle } from "@/lib/editor/codemirror";

const props = withDefaults(
  defineProps<{ modelValue: string; lang: EditorLang; rows?: number; placeholder?: string; label?: string }>(),
  { rows: 8, placeholder: undefined, label: undefined },
);
const emit = defineEmits<{ "update:modelValue": [string] }>();

const host = ref<HTMLDivElement | null>(null);
const ready = ref(false);
let editor: EditorHandle | null = null;
let gone = false;

// The YAML/JSON parser (~100 kB) comes with the field that needs it, not with every route that
// only shows data; the editor chunk shares it.
const parser = shallowRef<typeof parseStructured | null>(null);

onMounted(async () => {
  if (props.lang === "structured") {
    import("@/lib/structured").then((m) => (parser.value = m.parseStructured)).catch(() => undefined);
  }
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

/** A YAML/JSON field's parse error, shown under it (the form still checks its shape on save). */
const problem = computed(() => {
  if (props.lang !== "structured" || props.modelValue.trim() === "" || !parser.value) return null;
  const r = parser.value(props.modelValue);
  if (!("error" in r)) return null;
  return r.error.line ? `line ${r.error.line}: ${r.error.message}` : r.error.message;
});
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
    <p v-if="problem" class="mt-1 text-xs text-error" role="alert">not valid YAML or JSON — {{ problem }}</p>
  </div>
</template>
