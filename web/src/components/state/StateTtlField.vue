<script setup lang="ts">
// A state entry's TTL as a form edits it: no expiry, or expires an amount of a unit from now.
import { fieldClass } from "@/lib/formStyle";
import { TTL_UNITS, type TtlChoice } from "@/lib/state";

const model = defineModel<TtlChoice>({ required: true });
</script>

<template>
  <div class="flex flex-wrap items-center gap-2 text-sm">
    <select
      :value="model.expires ? 'in' : 'none'"
      aria-label="expiry"
      class="max-w-40"
      :class="fieldClass"
      @change="model = { ...model, expires: ($event.target as HTMLSelectElement).value === 'in' }"
    >
      <option value="none">no expiry</option>
      <option value="in">expires in</option>
    </select>
    <template v-if="model.expires">
      <input
        :value="model.amount"
        aria-label="TTL amount"
        inputmode="decimal"
        class="max-w-24 font-mono"
        :class="fieldClass"
        @input="model = { ...model, amount: ($event.target as HTMLInputElement).value }"
      />
      <select
        :value="model.unit"
        aria-label="TTL unit"
        class="max-w-32"
        :class="fieldClass"
        @change="model = { ...model, unit: ($event.target as HTMLSelectElement).value as TtlChoice['unit'] }"
      >
        <option v-for="u in TTL_UNITS" :key="u.unit" :value="u.unit">{{ u.label }}</option>
      </select>
    </template>
  </div>
</template>
