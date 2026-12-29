<script setup lang="ts">
// A list's filters (#53), driven by `useListFilter`: a search box plus facets. A short list shows
// each facet's values as one row of chips; a long one (`wantsFacets`) a faceted panel with a count
// per value. The state is the route query, so this component holds only the box being typed in.
// The default slot is the filtered list; when nothing matches, a line saying so replaces it.
import { ref, watch } from "vue";
import type { ListFilter } from "@/composables/useListFilter";
import { useTagsStore } from "@/stores/tags";
import { fieldClass } from "@/lib/formStyle";
import TagChip from "@/components/tags/TagChip.vue";

const props = defineProps<{ filter: ListFilter; placeholder?: string }>();
const tags = useTagsStore();

// While the box has focus it owns the text: a `router.replace` lands a tick later, and syncing
// back mid-typing would overwrite keys typed meanwhile.
const text = ref(props.filter.q);
const focused = ref(false);
watch(
  () => props.filter.q,
  (q) => {
    if (!focused.value) text.value = q;
  },
);

function input(e: Event): void {
  text.value = (e.target as HTMLInputElement).value;
  props.filter.setQ(text.value);
}

const chipClass = (selected: boolean) =>
  `inline-flex items-center gap-1.5 border px-1.5 py-0.5 text-xs ${
    selected ? "border-read text-read bg-read/10" : "border-border-strong text-ink-dim hover:border-read hover:text-ink"
  }`;
</script>

<template>
  <div class="mb-4 flex flex-col gap-3" role="search">
    <div class="flex flex-wrap items-center gap-3">
      <input
        :value="text"
        type="search"
        :placeholder="placeholder ?? 'filter by slug or text…'"
        :aria-label="placeholder ?? 'filter'"
        :class="fieldClass + ' max-w-72'"
        @input="input"
        @focus="focused = true"
        @blur="focused = false"
      />
      <!-- Chips: every facet inline, values without counts. -->
      <template v-if="!filter.faceted">
        <div v-for="f in filter.facets" :key="f.key" class="flex flex-wrap items-center gap-1" role="group" :aria-label="f.label">
          <span class="text-[10px] tracking-[0.15em] text-ink-faint uppercase">{{ f.label }}</span>
          <button
            v-for="o in f.options"
            :key="o.value"
            type="button"
            :aria-pressed="o.selected"
            :class="f.tags ? `rounded-sm ${o.selected ? 'ring-2 ring-read' : 'opacity-80 hover:opacity-100'}` : chipClass(o.selected)"
            @click="filter.toggle(f.key, o.value)"
          >
            <TagChip v-if="f.tags && tags.bySlug.get(o.value)" :tag="tags.bySlug.get(o.value)!" />
            <template v-else>{{ o.label }}</template>
          </button>
        </div>
      </template>
      <span class="ml-auto text-xs text-ink-faint">
        <template v-if="filter.active">{{ filter.shown }} of {{ filter.total }}</template>
        <button v-if="filter.active" type="button" class="ml-2 text-read hover:underline" @click="filter.clear()">clear</button>
      </span>
    </div>

    <!-- Faceted: one box per facet, every value with its count. -->
    <div v-if="filter.faceted && filter.facets.length" class="grid grid-cols-[repeat(auto-fill,minmax(13rem,1fr))] gap-3">
      <fieldset v-for="f in filter.facets" :key="f.key" class="border border-border bg-surface px-2 py-1.5">
        <legend class="px-1 text-[10px] tracking-[0.15em] text-ink-faint uppercase">{{ f.label }}</legend>
        <ul class="flex max-h-40 flex-col gap-0.5 overflow-y-auto">
          <li v-for="o in f.options" :key="o.value">
            <label class="flex cursor-pointer items-center gap-2 py-0.5 text-xs" :class="o.count === 0 && !o.selected ? 'opacity-50' : ''">
              <input type="checkbox" class="h-3.5 w-3.5 accent-read" :checked="o.selected" @change="filter.toggle(f.key, o.value)" />
              <TagChip v-if="f.tags && tags.bySlug.get(o.value)" :tag="tags.bySlug.get(o.value)!" />
              <span v-else class="truncate text-ink-dim">{{ o.label }}</span>
              <span class="ml-auto font-mono text-ink-faint">{{ o.count }}</span>
            </label>
          </li>
        </ul>
      </fieldset>
    </div>
  </div>
  <slot v-if="filter.shown > 0" />
  <p v-else class="border border-border px-3 py-6 text-center text-sm text-ink-dim">
    nothing matches the filter —
    <button type="button" class="text-read hover:underline" @click="filter.clear()">clear it</button>
  </p>
</template>
