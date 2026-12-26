<script setup lang="ts">
// Endpoint `aliases`: alias -> `{method: {instance, method}}`, `{script: slug}` or
// `{endpoint_tool: {endpoint, tool}}` — renames one tool. Two items offering a tool of the same
// name collide unless one is aliased. Each row picks one target from a flat list keyed
// `method:<instance>:<method>` / `script:<slug>` / `endpoint_tool:<endpoint>:<tool>`.
import { computed, ref, watch } from "vue";
import type { ApiCallView, InstanceView, PackAliasTarget, ScriptView } from "@/api";
import { fieldClass, ghostButtonClass, monoFieldClass, smallIconButtonClass } from "@/lib/formStyle";
import { aliasKey, aliasTarget } from "@/lib/endpointItems";

const props = defineProps<{
  modelValue: Record<string, PackAliasTarget>;
  instances: InstanceView[];
  apiCalls: ApiCallView[];
  scripts: ScriptView[];
  /** The tools of the nested endpoints, by their names there. */
  nestedTools?: { endpoint: string; tool: string }[];
  /** The commands the endpoint lists (Fáze 4). */
  commands?: string[];
}>();
const emit = defineEmits<{ "update:modelValue": [Record<string, PackAliasTarget>] }>();

interface Row {
  alias: string;
  key: string;
}

const keyOf = aliasKey;
const targetOf = aliasTarget;

const options = computed(() => {
  const out: { key: string; label: string }[] = [];
  for (const i of props.instances) {
    for (const c of props.apiCalls.filter((c) => c.service === i.service)) {
      out.push({ key: `method:${i.slug}:${c.slug}`, label: `${i.slug} · ${c.slug}` });
    }
  }
  for (const s of props.scripts) out.push({ key: `script:${s.slug}`, label: `script · ${s.slug}` });
  for (const c of props.commands ?? []) out.push({ key: `command:${c}`, label: `command · ${c}` });
  for (const n of props.nestedTools ?? []) {
    out.push({ key: `endpoint_tool:${n.endpoint}:${n.tool}`, label: `endpoint ${n.endpoint} · ${n.tool}` });
  }
  return out;
});

const rows = ref<Row[]>(Object.entries(props.modelValue).map(([alias, t]) => ({ alias, key: keyOf(t) })));

watch(
  () => props.modelValue,
  (next) => {
    const current = Object.fromEntries(rows.value.map((r) => [r.alias, r.key]));
    const incoming = Object.fromEntries(Object.entries(next).map(([a, t]) => [a, keyOf(t)]));
    if (JSON.stringify(current) !== JSON.stringify(incoming)) {
      rows.value = Object.entries(next).map(([alias, t]) => ({ alias, key: keyOf(t) }));
    }
  },
);

function commit(): void {
  const out: Record<string, PackAliasTarget> = {};
  for (const r of rows.value) {
    const t = targetOf(r.key);
    if (r.alias.length > 0 && t) out[r.alias] = t;
  }
  emit("update:modelValue", out);
}

function add(): void {
  rows.value = [...rows.value, { alias: "", key: options.value[0]?.key ?? "" }];
}

function removeAt(i: number): void {
  rows.value = rows.value.filter((_, idx) => idx !== i);
  commit();
}
</script>

<template>
  <div class="flex flex-col gap-1.5">
    <div v-for="(row, i) in rows" :key="i" class="flex items-center gap-2">
      <input
        v-model="row.alias"
        placeholder="exposed tool name"
        :class="monoFieldClass + ' max-w-48'"
        @blur="commit"
        @keydown.enter="commit"
      />
      <span class="text-ink-faint">&rarr;</span>
      <select v-model="row.key" :class="fieldClass" @change="commit">
        <option v-for="o in options" :key="o.key" :value="o.key">{{ o.label }}</option>
      </select>
      <button type="button" :class="smallIconButtonClass" title="remove" @click="removeAt(i)">&times;</button>
    </div>
    <button type="button" :class="ghostButtonClass + ' self-start'" @click="add">+ add alias</button>
  </div>
</template>
