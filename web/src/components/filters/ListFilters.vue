<script setup lang="ts">
// A list's filters and pages (#53, #64), driven by `useListFilter`: the filter bar (`FilterBar`:
// free text and `key: value` tokens), the server's total and prev/next. The state is the route
// query, so the bar holds only the text being typed. It also owns the list's states: a spinner and
// an error until the first page arrives, the `empty` slot when the unfiltered list has no row, and
// "nothing matches" when the filter leaves none; the default slot is the page's rows. Once loaded,
// the filter bar stays while the next page loads, so typing never loses the box.
import { computed } from "vue";
import type { ListFilter } from "@/composables/useListFilter";
import FilterBar from "./FilterBar.vue";
import LoadingState from "@/components/LoadingState.vue";
import ErrorState from "@/components/ErrorState.vue";

const props = defineProps<{ filter: ListFilter; placeholder?: string; label?: string }>();

const paged = computed(() => Number.isFinite(props.filter.limit) && (props.filter.total > props.filter.limit || props.filter.offset > 0));
const last = computed(() => props.filter.offset + props.filter.shown);

const pageButton = "border border-border-strong px-2 py-1 uppercase disabled:opacity-40";
</script>

<template>
  <LoadingState v-if="!filter.loaded && filter.loading" :label="label" />
  <template v-else-if="!filter.loaded && filter.error">
    <ErrorState :message="filter.error" @retry="filter.retry()" />
    <button v-if="filter.active" type="button" class="mt-2 text-sm text-read hover:underline" @click="filter.clear()">clear the filter</button>
  </template>
  <template v-else-if="!filter.active && filter.total === 0 && filter.offset === 0">
    <slot name="empty">
      <p class="border border-border px-3 py-6 text-center text-sm text-ink-dim">nothing here yet</p>
    </slot>
  </template>
  <template v-else>
    <div class="mb-4 flex flex-wrap items-center gap-3" role="search">
      <FilterBar :filter="filter" :placeholder="placeholder" />
      <span class="ml-auto text-xs text-ink-faint">
        <span class="list-total">{{ filter.total }} {{ filter.active ? "matching" : "total" }}</span>
        <button v-if="filter.active" type="button" class="ml-2 text-read hover:underline" @click="filter.clear()">clear</button>
      </span>
    </div>
    <p v-if="filter.error" class="mb-3 border border-error/40 bg-error/10 px-3 py-2 text-sm text-error" role="alert">
      {{ filter.error }}
      <button type="button" class="ml-2 underline" @click="filter.retry()">retry</button>
    </p>
    <slot v-if="filter.shown > 0" />
    <p v-else-if="filter.active" class="border border-border px-3 py-6 text-center text-sm text-ink-dim">
      nothing matches the filter —
      <button type="button" class="text-read hover:underline" @click="filter.clear()">clear it</button>
    </p>
    <p v-else class="border border-border px-3 py-6 text-center text-sm text-ink-dim">
      nothing on this page —
      <button type="button" class="text-read hover:underline" @click="filter.page(0)">first page</button>
    </p>
    <div v-if="paged" class="mt-3 flex items-center justify-between text-xs text-ink-faint">
      <span>{{ filter.shown > 0 ? `${filter.offset + 1}–${last}` : "—" }} of {{ filter.total }}</span>
      <div class="flex gap-2">
        <button type="button" :class="pageButton" :disabled="filter.offset === 0" @click="filter.page(filter.offset - filter.limit)">prev</button>
        <button type="button" :class="pageButton" :disabled="last >= filter.total" @click="filter.page(filter.offset + filter.limit)">next</button>
      </div>
    </div>
  </template>
</template>
