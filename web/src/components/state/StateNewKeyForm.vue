<script setup lang="ts">
// A new state key (#81): namespace + key, a JSON/YAML value or a secret to hash, and a TTL. Sent
// with `expected_version: 0` (only if absent), so a key that exists already is refused rather
// than overwritten.
import { ref } from "vue";
import { errorMessages, stateApi } from "@/api";
import type { StateAddr, StateMode } from "@/api";
import DetailSection from "@/components/DetailSection.vue";
import FormField from "@/components/form/FormField.vue";
import ValidationErrors from "@/components/form/ValidationErrors.vue";
import CodeEditor from "@/components/code/CodeEditor.vue";
import StateTtlField from "./StateTtlField.vue";
import { fieldClass, ghostButtonClass, writeButtonClass } from "@/lib/formStyle";
import { parseStructured, structuredError } from "@/lib/structured";
import { choiceTtl, isStale, noTtl } from "@/lib/state";

const props = defineProps<{ partition: string }>();
const emit = defineEmits<{ created: [StateAddr]; cancel: [] }>();

const namespace = ref("");
const key = ref("");
const mode = ref<StateMode>("value");
const text = ref("");
const secret = ref("");
const ttl = ref(noTtl());
const errors = ref<string[]>([]);
const busy = ref(false);

async function save(): Promise<void> {
  errors.value = [];
  const problems: string[] = [];
  // What is sent is what was checked: surrounding whitespace never becomes part of a name.
  const ns = namespace.value.trim();
  const k = key.value.trim();
  if (!ns) problems.push("namespace is required");
  if (!k) problems.push("key is required");
  const t = choiceTtl(ttl.value);
  if ("error" in t) problems.push(t.error);
  let content: { value: unknown } | { hash: string } | null = null;
  if (mode.value === "hash") {
    if (secret.value === "") problems.push("the secret is required");
    else content = { hash: secret.value };
  } else {
    const parsed = parseStructured(text.value);
    if ("error" in parsed) problems.push(structuredError("value", parsed.error));
    else content = { value: parsed.value };
  }
  if (problems.length || !content || "error" in t) {
    errors.value = problems;
    return;
  }
  const addr = { partition: props.partition, namespace: ns, key: k };
  busy.value = true;
  try {
    await stateApi.set(addr, { ...content, ttl_ms: t.ttl, expected_version: 0 });
    secret.value = "";
    emit("created", addr);
  } catch (e) {
    errors.value = isStale(e) ? ["this key exists already — open it from the list to change it"] : errorMessages(e);
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <DetailSection title="add a key">
    <form class="flex flex-col gap-3" autocomplete="off" @submit.prevent="save">
      <ValidationErrors :errors="errors" />
      <div class="flex flex-wrap gap-3">
        <FormField label="namespace" required>
          <input v-model="namespace" aria-label="namespace" class="max-w-64 font-mono" :class="fieldClass" />
        </FormField>
        <FormField label="key" required>
          <input v-model="key" aria-label="key" class="max-w-64 font-mono" :class="fieldClass" />
        </FormField>
        <FormField label="mode">
          <select v-model="mode" aria-label="mode" class="max-w-48" :class="fieldClass">
            <option value="value">value (JSON)</option>
            <option value="hash">hash (a secret, never shown)</option>
          </select>
        </FormField>
      </div>
      <FormField v-if="mode === 'value'" label="value (YAML or JSON)" required>
        <CodeEditor v-model="text" lang="structured" :rows="6" label="value" />
      </FormField>
      <FormField v-else label="secret (stored as a hash, never shown again)" required>
        <input v-model="secret" type="password" aria-label="secret" autocomplete="new-password" class="max-w-md" :class="fieldClass" />
      </FormField>
      <FormField label="expiry">
        <StateTtlField v-model="ttl" />
      </FormField>
      <div class="flex gap-3">
        <button type="submit" :class="writeButtonClass" :disabled="busy">add</button>
        <button type="button" :class="ghostButtonClass" @click="emit('cancel')">cancel</button>
      </div>
    </form>
  </DetailSection>
</template>
