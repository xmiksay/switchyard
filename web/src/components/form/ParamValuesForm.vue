<script setup lang="ts">
// One typed field per param of an agent (#51): an enum is a select, a boolean a select of
// unset / true / false (an unset one is not sent), a number a number input, a list one item per line, anything else text. The fields are the
// parent's (`lib/paramForm`: `initialFields` prefills defaults, `paramValues` converts and checks);
// this only draws them and the problem (an error) or doubt (a warning) each has.
import type { PackCommandParam } from "@/api";
import { enumKey } from "@/lib/paramForm";
import type { ParamField } from "@/lib/paramForm";
import { fieldClass, textareaClass } from "@/lib/formStyle";

const props = defineProps<{
  params: PackCommandParam[];
  fields: Record<string, ParamField>;
  errors: Record<string, string>;
  /** Not blocking: a pattern the value seems not to match (`lib/paramForm`). */
  warnings?: Record<string, string>;
}>();
const emit = defineEmits<{ "update:fields": [Record<string, ParamField>] }>();

function set(name: string, value: ParamField): void {
  emit("update:fields", { ...props.fields, [name]: value });
}
function text(name: string): string {
  return props.fields[name] ?? "";
}
</script>

<template>
  <p v-if="params.length === 0" class="text-xs text-ink-faint italic">this agent takes no params</p>
  <div v-else class="flex flex-col gap-2">
    <div v-for="p in params" :key="p.name" class="flex flex-col gap-1 sm:flex-row sm:items-start sm:gap-3" :data-param="p.name">
      <label :for="`param-${p.name}`" class="w-40 shrink-0 pt-1.5 font-mono text-xs text-ink-dim" :title="p.description">
        {{ p.name }}<span v-if="p.required" class="text-write">*</span>
        <span class="ml-1 text-[10px] text-ink-faint">{{ p.type }}</span>
      </label>
      <div class="flex min-w-0 flex-1 flex-col gap-1">
        <select
          v-if="p.enum_values?.length"
          :id="`param-${p.name}`"
          :value="text(p.name)"
          :class="fieldClass"
          @change="set(p.name, ($event.target as HTMLSelectElement).value)"
        >
          <option value="">{{ p.required ? "— choose —" : "— none —" }}</option>
          <option v-for="(v, i) in p.enum_values" :key="i" :value="enumKey(v)">
            {{ typeof v === "string" ? v : JSON.stringify(v) }}
          </option>
        </select>
        <select
          v-else-if="p.type === 'boolean'"
          :id="`param-${p.name}`"
          :value="text(p.name)"
          class="max-w-40"
          :class="fieldClass"
          @change="set(p.name, ($event.target as HTMLSelectElement).value)"
        >
          <option value="">{{ p.required ? "— choose —" : "— not set —" }}</option>
          <option value="true">true</option>
          <option value="false">false</option>
        </select>
        <textarea
          v-else-if="p.type === 'string_array'"
          :id="`param-${p.name}`"
          rows="2"
          placeholder="one item per line"
          :value="text(p.name)"
          :class="textareaClass"
          @input="set(p.name, ($event.target as HTMLTextAreaElement).value)"
        />
        <input
          v-else
          :id="`param-${p.name}`"
          :type="p.type === 'string' ? 'text' : 'number'"
          :step="p.type === 'integer' ? '1' : p.type === 'number' ? 'any' : undefined"
          :placeholder="p.pattern ? `matches ${p.pattern}` : undefined"
          :value="text(p.name)"
          :class="fieldClass"
          @input="set(p.name, ($event.target as HTMLInputElement).value)"
        />
        <span v-if="p.description" class="text-[11px] text-ink-faint">{{ p.description }}</span>
        <span v-if="errors[p.name]" class="text-xs text-error">{{ errors[p.name] }}</span>
        <span v-else-if="warnings?.[p.name]" class="text-xs text-write" data-warning>{{ warnings[p.name] }}</span>
      </div>
    </div>
  </div>
</template>
