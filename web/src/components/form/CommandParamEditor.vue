<script setup lang="ts">
// A command's params: name, type, required, `pattern` (a full match every value must pass) and
// `allow_dash` (whether a value may start its argv element with `-`, i.e. become an option).
import type { PackCommandParam, ParamType } from "@/api";
import { checkboxClass, fieldClass, ghostButtonClass, monoFieldClass, smallIconButtonClass } from "@/lib/formStyle";

const props = defineProps<{ modelValue: PackCommandParam[] }>();
const emit = defineEmits<{ "update:modelValue": [PackCommandParam[]] }>();

const types: ParamType[] = ["string", "integer", "number", "boolean", "string_array"];

function set(i: number, patch: Partial<PackCommandParam>): void {
  const next = props.modelValue.map((p, idx) => (idx === i ? { ...p, ...patch } : p));
  emit("update:modelValue", next);
}

function add(): void {
  emit("update:modelValue", [...props.modelValue, { name: "", type: "string", required: true }]);
}

function removeAt(i: number): void {
  emit("update:modelValue", props.modelValue.filter((_, idx) => idx !== i));
}
</script>

<template>
  <div class="flex flex-col gap-2">
    <div v-for="(p, i) in props.modelValue" :key="i" class="grid grid-cols-[10rem_8rem_auto_1fr_auto_auto] items-center gap-2">
      <input :value="p.name" :class="monoFieldClass" placeholder="name" @input="set(i, { name: ($event.target as HTMLInputElement).value })" />
      <select :value="p.type" :class="fieldClass" @change="set(i, { type: ($event.target as HTMLSelectElement).value as ParamType })">
        <option v-for="t in types" :key="t" :value="t">{{ t }}</option>
      </select>
      <label class="flex items-center gap-1 text-xs text-ink-dim">
        <input type="checkbox" :class="checkboxClass" :checked="p.required ?? false" @change="set(i, { required: ($event.target as HTMLInputElement).checked })" />
        required
      </label>
      <input
        :value="p.pattern ?? ''"
        :class="monoFieldClass"
        placeholder="pattern (full match), e.g. [a-z0-9.-]+"
        @input="set(i, { pattern: ($event.target as HTMLInputElement).value || undefined })"
      />
      <label class="flex items-center gap-1 text-xs text-ink-dim" title="a value may start its element with '-' (become an option)">
        <input type="checkbox" :class="checkboxClass" :checked="p.allow_dash ?? false" @change="set(i, { allow_dash: ($event.target as HTMLInputElement).checked || undefined })" />
        allow -
      </label>
      <button type="button" :class="smallIconButtonClass" title="remove" @click="removeAt(i)">×</button>
    </div>
    <div>
      <button type="button" :class="ghostButtonClass" @click="add">add param</button>
    </div>
  </div>
</template>
