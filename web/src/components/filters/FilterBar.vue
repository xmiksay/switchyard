<script setup lang="ts">
// The filter bar (#80): one box for a list's whole filter, GitLab-style. Free text is the search
// (`q`); `key:` starts a token — the box offers the list's facet keys, then the key's values
// (an enum's from the contract, an open facet's from the facet route, filtered here by what is
// typed) in a WAI-ARIA combobox. A picked value is a token: a button that edits it, beside one
// that removes it. Keyboard and editing: `composables/useFilterBar`.
import { computed, nextTick, ref } from "vue";
import type { ListFilter } from "@/composables/useListFilter";
import { useFilterBar } from "@/composables/useFilterBar";
import { tokenLabel } from "@/lib/filterTokens";

const props = defineProps<{ filter: ListFilter; placeholder?: string }>();
const bar = useFilterBar(() => props.filter);
const box = ref<HTMLInputElement | null>(null);

const uid = Math.random().toString(36).slice(2, 8);
const listId = `filter-options-${uid}`;
const optionId = (i: number) => `filter-option-${uid}-${i}`;

const labels = computed(() => bar.tokens.value.map((t) => tokenLabel(t, bar.facets.value)));
const hint = computed(() => {
  const keys = bar.facets.value.filter((f) => f.key !== "tag_mode").map((f) => `${f.key}:`);
  if (props.placeholder) return props.placeholder;
  return props.filter.text ? `search, or filter by ${keys.slice(0, 3).join(" ")}…` : `filter by ${keys.join(" ")}`;
});

/** Opens a token in the box, its value selected so typing replaces it. */
function edit(index: number): void {
  bar.startEdit(index);
  void nextTick(() => {
    const el = box.value;
    if (!el) return;
    el.focus();
    el.setSelectionRange(el.value.indexOf(":") + 1, el.value.length);
  });
}

/** Backspace or Delete on a focused token removes it; the box takes the focus. */
function tokenKey(e: KeyboardEvent, index: number): void {
  if (e.key !== "Backspace" && e.key !== "Delete") return;
  e.preventDefault();
  bar.remove(index);
  box.value?.focus();
}
</script>

<template>
  <div class="relative min-w-0 flex-1">
    <div
      class="flex flex-wrap items-center gap-1 border bg-surface px-1.5 py-1"
      :class="bar.editing.value ? 'border-read' : 'border-border-strong focus-within:border-read'"
    >
      <span
        v-for="(t, i) in bar.tokens.value"
        :key="`${t.key}:${t.value}`"
        class="filter-token inline-flex items-stretch border text-xs"
        :class="bar.editing.value?.index === i ? 'border-read bg-read/10' : 'border-border-strong bg-surface-raised'"
      >
        <button
          type="button"
          class="token-edit px-1.5 py-0.5 hover:text-read"
          :aria-label="`edit filter ${labels[i]!.key}: ${labels[i]!.value}`"
          @click="edit(i)"
          @keydown="tokenKey($event, i)"
        >
          <span class="text-ink-faint">{{ labels[i]!.key }}:</span>
          <span class="ml-1 text-ink">{{ labels[i]!.value }}</span>
        </button>
        <button
          type="button"
          class="token-remove border-l border-border-strong px-1 text-ink-faint hover:text-error"
          :aria-label="`remove filter ${labels[i]!.key}: ${labels[i]!.value}`"
          @click="bar.remove(i)"
        >
          &times;
        </button>
      </span>
      <input
        ref="box"
        :value="bar.text.value"
        type="search"
        role="combobox"
        autocomplete="off"
        spellcheck="false"
        :placeholder="bar.tokens.value.length ? '' : hint"
        :aria-label="placeholder ?? 'filter'"
        aria-autocomplete="list"
        :aria-expanded="bar.open.value"
        :aria-controls="listId"
        :aria-activedescendant="bar.open.value && bar.options.value[bar.active.value] ? optionId(bar.active.value) : undefined"
        class="min-w-40 flex-1 bg-transparent px-1 py-0.5 text-sm text-ink placeholder:text-ink-faint focus:outline-none"
        @input="bar.input(($event.target as HTMLInputElement).value)"
        @keydown="bar.keydown"
        @focus="bar.focus"
        @blur="bar.blur"
      />
    </div>
    <div
      v-show="bar.open.value"
      @mousedown.prevent
      class="absolute top-full left-0 z-20 mt-1 w-80 max-w-full border border-border-strong bg-surface-raised py-1 shadow-lg"
    >
      <ul :id="listId" role="listbox" :aria-label="bar.draft.value.key ? `${bar.draft.value.key} values` : 'filter keys'" class="max-h-64 overflow-y-auto">
        <li
          v-for="(o, i) in bar.options.value"
          :id="optionId(i)"
          :key="o.kind === 'key' ? `k:${o.key}` : `v:${o.free ? '+' : ''}${o.value}`"
          role="option"
          :aria-selected="i === bar.active.value"
          class="flex cursor-pointer items-center gap-2 px-2 py-1 text-xs"
          :class="i === bar.active.value ? 'bg-surface text-ink' : 'text-ink-dim'"
          @mousedown.prevent="bar.pick(o)"
          @mouseenter="bar.active.value = i"
        >
          <template v-if="o.kind === 'key'">
            <span class="font-mono text-ink">{{ o.key }}:</span>
            <span v-if="o.label !== o.key" class="text-ink-faint">{{ o.label }}</span>
          </template>
          <template v-else>
            <span v-if="o.free" class="text-ink-faint">use</span>
            <span class="truncate" :class="o.free ? 'font-mono' : ''">{{ o.label }}</span>
            <span v-if="o.label !== o.value && !o.free" class="font-mono text-ink-faint">{{ o.value }}</span>
            <span v-if="o.count !== undefined" class="facet-count ml-auto text-ink-faint">{{ o.count }}</span>
          </template>
        </li>
      </ul>
      <p v-if="bar.draft.value.key && bar.options.value.length === 0" class="px-2 py-1 text-xs text-ink-faint">no matching value</p>
      <p v-if="bar.truncated.value" class="facet-truncated border-t border-border px-2 py-1 text-[11px] text-ink-faint">
        More values exist than shown — type the full value and pick “use …”
      </p>
    </div>
  </div>
</template>
