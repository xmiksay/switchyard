<script setup lang="ts" generic="S extends string">
// The sort bar of a server-sorted list (#64): a field select (left out when the list sorts by one
// field only) and the order toggle. The state is the route query (`useListSort`).
import { fieldClass, ghostButtonClass } from "@/lib/formStyle";
import type { SortOrder } from "@/lib/listSort";

const props = defineProps<{
  id: string;
  sorts: readonly S[];
  sort: S;
  order: SortOrder;
  label?: (sort: S) => string;
  /** How each order reads, `[ascending, descending]`. */
  orders?: [string, string];
}>();
const emit = defineEmits<{ set: [next: { sort?: S; order?: SortOrder }] }>();
const name = (s: S) => props.label?.(s) ?? s;
</script>

<template>
  <div class="mb-3 flex items-center gap-2 text-xs text-ink-dim">
    <template v-if="sorts.length > 1">
      <label :for="id">sort by</label>
      <select :id="id" :value="sort" class="max-w-40" :class="fieldClass" @change="emit('set', { sort: ($event.target as HTMLSelectElement).value as S })">
        <option v-for="s in sorts" :key="s" :value="s">{{ name(s) }}</option>
      </select>
    </template>
    <button type="button" :class="ghostButtonClass" @click="emit('set', { order: order === 'asc' ? 'desc' : 'asc' })">
      {{ order === "asc" ? (orders?.[0] ?? "ascending") : (orders?.[1] ?? "descending") }}
    </button>
  </div>
</template>
