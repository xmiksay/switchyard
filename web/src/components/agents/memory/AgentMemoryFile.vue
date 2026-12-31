<script setup lang="ts">
// One memory file of an agent (#65): its text (a merge's markers shown plainly), and for a writer
// edit, delete and — `file: null` — create. Every write carries the version the file was read at.
// A save the stored file moved under (`409`: a run or another person wrote it) changes nothing: the
// stored text and yours are shown as a diff, to take the stored one and edit on, or to save yours
// over it (at the stored version). A person's save never merges; it also clears a conflict flag.
import { computed, onMounted, ref, watch } from "vue";
import { agentMemoryApi, errorMessage, errorMessages } from "@/api";
import type { MemoryFileView } from "@/api";
import { useSessionStore } from "@/stores/session";
import CodeEditor from "@/components/code/CodeEditor.vue";
import LineDiff from "@/components/code/LineDiff.vue";
import LoadingState from "@/components/LoadingState.vue";
import ErrorState from "@/components/ErrorState.vue";
import StatusPill from "@/components/StatusPill.vue";
import ConfirmButton from "@/components/form/ConfirmButton.vue";
import FormField from "@/components/form/FormField.vue";
import ValidationErrors from "@/components/form/ValidationErrors.vue";
import MemoryContent from "./MemoryContent.vue";
import { byLabel, contentError, fileError, staleVersion, writeErrors } from "@/lib/memory";
import { formatDateTime } from "@/lib/format";
import { fieldClass, ghostButtonClass, primaryButtonClass, writeButtonClass } from "@/lib/formStyle";

const props = defineProps<{ slug: string; file: MemoryFileView | null; canWrite: boolean }>();
const emit = defineEmits<{ saved: [MemoryFileView]; deleted: []; close: [] }>();
const session = useSessionStore();

const shown = ref<MemoryFileView | null>(null);
const loading = ref(false);
const loadError = ref<string | null>(null);
const editing = ref(props.file === null);
const name = ref("");
const text = ref("# \n");
const base = ref<number | null>(null);
/** A write refused as stale: what is stored now (`null`: deleted meanwhile). */
const stale = ref<{ stored: MemoryFileView | null } | null>(null);
const errors = ref<string[]>([]);
const busy = ref(false);

const fileName = computed(() => props.file?.file ?? name.value);
const hints = computed(() => (editing.value ? [props.file ? null : fileError(name.value), contentError(text.value)].filter((h): h is string => h !== null) : []));

async function load(): Promise<void> {
  if (!props.file) return;
  loading.value = true;
  loadError.value = null;
  try {
    shown.value = await agentMemoryApi.file(props.slug, props.file.file);
  } catch (e) {
    loadError.value = errorMessage(e);
  } finally {
    loading.value = false;
  }
}
onMounted(load);
// A run (or another tab) wrote it meanwhile: show the new text, unless it is being edited.
watch(
  () => props.file?.version,
  (v) => {
    if (v !== undefined && v !== shown.value?.version && !editing.value) void load();
  },
);

function startEdit(): void {
  if (!shown.value) return;
  text.value = shown.value.content ?? "";
  base.value = shown.value.version;
  errors.value = [];
  stale.value = null;
  editing.value = true;
}

function cancel(): void {
  if (!props.file) emit("close");
  editing.value = false;
  stale.value = null;
  errors.value = [];
}

/** The stored file now (`null`: gone). */
async function storedNow(): Promise<MemoryFileView | null> {
  return agentMemoryApi.file(props.slug, fileName.value).catch(() => null);
}

async function save(): Promise<void> {
  errors.value = [];
  busy.value = true;
  try {
    const saved = await agentMemoryApi.put(props.slug, fileName.value, text.value, base.value);
    shown.value = saved;
    editing.value = false;
    stale.value = null;
    emit("saved", saved);
  } catch (e) {
    if (staleVersion(e) !== undefined) stale.value = { stored: await storedNow() };
    else errors.value = writeErrors(e);
  } finally {
    busy.value = false;
  }
}

/** Edit on from the stored text, at its version. */
function takeStored(): void {
  const stored = stale.value?.stored ?? null;
  text.value = stored?.content ?? text.value;
  base.value = stored?.version ?? null;
  stale.value = null;
}

/** Save what was typed over the stored text (or recreate a file deleted meanwhile). */
function overwrite(): void {
  base.value = stale.value?.stored?.version ?? null;
  stale.value = null;
  void save();
}

async function remove(): Promise<void> {
  if (!shown.value) return;
  errors.value = [];
  busy.value = true;
  try {
    await agentMemoryApi.remove(props.slug, shown.value.file, shown.value.version);
    emit("deleted");
  } catch (e) {
    if (staleVersion(e) !== undefined) {
      errors.value = ["It changed since you opened it: the stored version is shown now. Delete again if it should go."];
      await load();
    } else errors.value = errorMessages(e);
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <div class="flex flex-col gap-3 border border-border p-3" :data-file="fileName">
    <div class="flex flex-wrap items-center gap-3">
      <span class="font-mono text-sm text-ink">{{ file ? `${file.file}.md` : "new memory" }}</span>
      <template v-if="shown">
        <span class="text-xs text-ink-faint">version {{ shown.version }} · {{ formatDateTime(shown.updated_at) }} · {{ byLabel(shown.updated_by, session.me?.id) }}</span>
        <StatusPill v-if="shown.conflict" label="conflict" tone="error" />
      </template>
      <div class="ml-auto flex gap-2">
        <template v-if="canWrite && shown && !editing">
          <button type="button" :class="writeButtonClass" @click="startEdit">edit</button>
          <ConfirmButton label="delete" :pending="busy" @confirm="remove" />
        </template>
        <button v-if="!editing" type="button" :class="ghostButtonClass" @click="emit('close')">close</button>
      </div>
    </div>
    <ValidationErrors :errors="errors" />

    <div v-if="stale" role="alert" class="flex flex-col gap-2 border border-partial/40 bg-partial/10 px-3 py-3">
      <p class="text-sm text-ink">
        <template v-if="stale.stored">
          It changed since you opened it: version {{ stale.stored.version }} by {{ byLabel(stale.stored.updated_by, session.me?.id) }} is stored now.
          Nothing was saved. <span class="text-error">-</span> the stored text, <span class="text-ok">+</span> yours:
        </template>
        <template v-else>It was deleted since you opened it. Nothing was saved.</template>
      </p>
      <LineDiff v-if="stale.stored" :before="stale.stored.content ?? ''" :after="text" />
      <div class="flex gap-2">
        <button v-if="stale.stored" type="button" :class="ghostButtonClass" @click="takeStored">take stored and edit on</button>
        <button type="button" :class="primaryButtonClass" :disabled="busy" @click="overwrite">{{ stale.stored ? "save mine over it" : "recreate with mine" }}</button>
      </div>
    </div>

    <form v-if="editing" class="flex flex-col gap-3" @submit.prevent="save">
      <FormField v-if="!file" label="name (the file is <name>.md)" required>
        <input v-model="name" class="max-w-sm font-mono" :class="fieldClass" placeholder="deploy-order" aria-label="memory name" />
      </FormField>
      <FormField label="content (line 1: '# <brief>' — the index lists it)">
        <CodeEditor v-model="text" lang="markdown" :rows="12" label="memory content" />
      </FormField>
      <ul v-if="hints.length" class="text-xs text-partial">
        <li v-for="h in hints" :key="h">{{ h }}</li>
      </ul>
      <div class="flex gap-3">
        <button type="submit" :class="writeButtonClass" :disabled="busy || stale !== null">save</button>
        <button type="button" :class="ghostButtonClass" @click="cancel">cancel</button>
      </div>
    </form>
    <template v-else>
      <LoadingState v-if="loading && !shown" label="loading memory" />
      <ErrorState v-else-if="loadError" :message="loadError" @retry="load" />
      <MemoryContent v-else-if="shown" :content="shown.content ?? ''" />
    </template>
  </div>
</template>
