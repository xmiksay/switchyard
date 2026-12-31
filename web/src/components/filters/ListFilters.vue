<script setup lang="ts">
// A list's filters and pages (#53, #64), driven by `useListFilter`: a search box plus facets, the
// server's total and prev/next. A small list shows each facet's values as one row of chips; a
// longer one (`wantsFacets`) a faceted panel. An open facet's value shows how many rows carry it. The state is the route query, so this component holds only
// the box being typed in. It also owns the list's states: a spinner and an error until the first
// page arrives, the `empty` slot when the unfiltered list has no row, and "nothing matches" when
// the filter leaves none; the default slot is the page's rows. Once loaded, the filter bar stays
// while the next page loads, so typing never loses the box.
import { computed, ref, watch } from "vue";
import type { ListFilter } from "@/composables/useListFilter";
import { useTagsStore } from "@/stores/tags";
import { fieldClass } from "@/lib/formStyle";
import TagChip from "@/components/tags/TagChip.vue";
import LoadingState from "@/components/LoadingState.vue";
import ErrorState from "@/components/ErrorState.vue";

const props = defineProps<{ filter: ListFilter; placeholder?: string; label?: string }>();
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

/** `any`/`all` matters once two tags are picked; shown while `all` is on, so it can be undone. */
const tagModeShown = computed(() => {
  const tagFacet = props.filter.facets.find((f) => f.tags);
  return !!tagFacet && (tagFacet.options.filter((o) => o.selected).length > 1 || props.filter.tagMode === "all");
});
const paged = computed(() => Number.isFinite(props.filter.limit) && (props.filter.total > props.filter.limit || props.filter.offset > 0));
const last = computed(() => props.filter.offset + props.filter.shown);

const chipClass = (selected: boolean) =>
  `inline-flex items-center gap-1.5 border px-1.5 py-0.5 text-xs ${
    selected ? "border-read text-read bg-read/10" : "border-border-strong text-ink-dim hover:border-read hover:text-ink"
  }`;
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
        <!-- Chips: every facet inline. -->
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
              <span v-if="o.count !== undefined" class="facet-count text-ink-faint">{{ o.count }}</span>
            </button>
          </div>
        </template>
        <div v-if="tagModeShown" class="flex items-center gap-1" role="group" aria-label="tag mode">
          <span class="text-[10px] tracking-[0.15em] text-ink-faint uppercase">tags</span>
          <button type="button" :aria-pressed="filter.tagMode === 'any'" :class="chipClass(filter.tagMode === 'any')" @click="filter.setTagMode('any')">
            any
          </button>
          <button type="button" :aria-pressed="filter.tagMode === 'all'" :class="chipClass(filter.tagMode === 'all')" @click="filter.setTagMode('all')">
            all
          </button>
        </div>
        <span class="ml-auto text-xs text-ink-faint">
          <span class="list-total">{{ filter.total }} {{ filter.active ? "matching" : "total" }}</span>
          <button v-if="filter.active" type="button" class="ml-2 text-read hover:underline" @click="filter.clear()">clear</button>
        </span>
      </div>

      <!-- Faceted: one box per facet. -->
      <div v-if="filter.faceted && filter.facets.length" class="grid grid-cols-[repeat(auto-fill,minmax(13rem,1fr))] gap-3">
        <fieldset v-for="f in filter.facets" :key="f.key" class="border border-border bg-surface px-2 py-1.5">
          <legend class="px-1 text-[10px] tracking-[0.15em] text-ink-faint uppercase">{{ f.label }}</legend>
          <ul class="flex max-h-40 flex-col gap-0.5 overflow-y-auto">
            <li v-for="o in f.options" :key="o.value">
              <label class="flex cursor-pointer items-center gap-2 py-0.5 text-xs">
                <input type="checkbox" class="h-3.5 w-3.5 accent-read" :checked="o.selected" @change="filter.toggle(f.key, o.value)" />
                <TagChip v-if="f.tags && tags.bySlug.get(o.value)" :tag="tags.bySlug.get(o.value)!" />
                <span v-else class="truncate text-ink-dim">{{ o.label }}</span>
                <span v-if="o.count !== undefined" class="facet-count ml-auto text-ink-faint">{{ o.count }}</span>
              </label>
            </li>
          </ul>
        </fieldset>
      </div>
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
