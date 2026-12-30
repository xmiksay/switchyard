<script setup lang="ts">
// The writes of one state entry (#81), shown only where its partition is writable: edit the value
// (a `value` entry) or replace the secret (a `hash` entry — never shown, so there is nothing to
// edit), change the TTL, delete. Every write carries the version the page loaded, so one that a
// script (or another person) wrote meanwhile is refused (409) and the page asks for a reload.
import { ref, watch } from "vue";
import { errorMessages, stateApi } from "@/api";
import type { StateAddr, StateEntry } from "@/api";
import DetailSection from "@/components/DetailSection.vue";
import FormField from "@/components/form/FormField.vue";
import ConfirmButton from "@/components/form/ConfirmButton.vue";
import ValidationErrors from "@/components/form/ValidationErrors.vue";
import CodeEditor from "@/components/code/CodeEditor.vue";
import StateTtlField from "./StateTtlField.vue";
import { fieldClass, ghostButtonClass, primaryButtonClass, writeButtonClass } from "@/lib/formStyle";
import { formatStructured, parseStructured, structuredError } from "@/lib/structured";
import { choiceTtl, isStale, noTtl, STALE_MESSAGE } from "@/lib/state";

const props = defineProps<{ entry: StateEntry; addr: StateAddr }>();
const emit = defineEmits<{ saved: [StateEntry]; deleted: []; reload: [] }>();

const editing = ref(false);
const text = ref("");
const secret = ref("");
const ttl = ref(noTtl());
const errors = ref<string[]>([]);
const stale = ref(false);
const busy = ref<"value" | "ttl" | "delete" | null>(null);

// A fresh entry (saved or reloaded) starts the forms over from what the server holds.
watch(
  () => props.entry,
  () => {
    editing.value = false;
    stale.value = false;
    ttl.value = { ...noTtl(), expires: props.entry.expires_at !== null };
  },
  { immediate: true },
);

function startEdit(): void {
  text.value = formatStructured(props.entry.value ?? null);
  errors.value = [];
  editing.value = true;
}

async function run(what: "value" | "ttl" | "delete", write: () => Promise<StateEntry | void>): Promise<void> {
  errors.value = [];
  busy.value = what;
  try {
    const out = await write();
    if (out) emit("saved", out);
    else emit("deleted");
  } catch (e) {
    stale.value = isStale(e);
    errors.value = stale.value ? [] : errorMessages(e);
  } finally {
    busy.value = null;
  }
}

function saveValue(): void {
  const parsed = parseStructured(text.value);
  if ("error" in parsed) {
    errors.value = [structuredError("value", parsed.error)];
    return;
  }
  void run("value", () => stateApi.set(props.addr, { value: parsed.value, expected_version: props.entry.version }));
}

function replaceSecret(): void {
  if (secret.value === "") {
    errors.value = ["the new secret is required"];
    return;
  }
  const hash = secret.value;
  secret.value = "";
  void run("value", () => stateApi.set(props.addr, { hash, expected_version: props.entry.version }));
}

function retime(): void {
  const t = choiceTtl(ttl.value);
  if ("error" in t) {
    errors.value = [t.error];
    return;
  }
  void run("ttl", () => stateApi.retime(props.addr, t.ttl, props.entry.version));
}
</script>

<template>
  <div class="flex flex-col gap-6">
    <div v-if="stale" role="alert" class="flex items-start justify-between gap-4 border border-partial/40 bg-partial/10 px-4 py-3">
      <p class="text-sm text-ink">{{ STALE_MESSAGE }}</p>
      <button type="button" :class="primaryButtonClass" @click="emit('reload')">reload</button>
    </div>
    <ValidationErrors :errors="errors" />

    <DetailSection v-if="entry.mode === 'value'" title="edit value">
      <button v-if="!editing" type="button" :class="writeButtonClass" @click="startEdit">edit value</button>
      <form v-else class="flex flex-col gap-3" @submit.prevent="saveValue">
        <FormField label="value (YAML or JSON)">
          <CodeEditor v-model="text" lang="structured" :rows="10" label="value" />
        </FormField>
        <div class="flex gap-3">
          <button type="submit" :class="writeButtonClass" :disabled="busy !== null">save</button>
          <button type="button" :class="ghostButtonClass" @click="editing = false">cancel</button>
        </div>
      </form>
    </DetailSection>

    <DetailSection v-else title="replace secret">
      <form class="flex flex-col gap-3" autocomplete="off" @submit.prevent="replaceSecret">
        <FormField label="new secret (stored as a hash, never shown)">
          <input v-model="secret" type="password" aria-label="new secret" autocomplete="new-password" class="max-w-md" :class="fieldClass" />
        </FormField>
        <div>
          <button type="submit" :class="writeButtonClass" :disabled="busy !== null">replace secret</button>
        </div>
      </form>
    </DetailSection>

    <DetailSection title="expiry">
      <form class="flex flex-wrap items-center gap-3" @submit.prevent="retime">
        <StateTtlField v-model="ttl" />
        <button type="submit" :class="primaryButtonClass" :disabled="busy !== null">apply</button>
      </form>
    </DetailSection>

    <div>
      <ConfirmButton label="delete key" :pending="busy === 'delete'" @confirm="run('delete', () => stateApi.remove(addr))" />
    </div>
  </div>
</template>
