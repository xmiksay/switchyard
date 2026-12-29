<script setup lang="ts">
// Picks tags from the store only (#53) — typing filters existing tags by slug or name, it never
// creates one (an admin does that on the Tags page). The model is the tag slugs.
import { computed, onMounted, ref } from "vue";
import { useTagsStore } from "@/stores/tags";
import { fieldClass } from "@/lib/formStyle";
import TagChip from "./TagChip.vue";

const props = defineProps<{ modelValue: readonly string[]; disabled?: boolean }>();
const emit = defineEmits<{ "update:modelValue": [string[]] }>();

const store = useTagsStore();
onMounted(store.ensure);

const query = ref("");
const open = ref(false);
const active = ref(0);
const listId = `tag-options-${Math.random().toString(36).slice(2, 8)}`;

const chosen = computed(() => store.known(props.modelValue));
const options = computed(() => {
  const q = query.value.trim().toLowerCase();
  return store.items.filter(
    (t) => !props.modelValue.includes(t.slug) && (!q || t.slug.includes(q) || t.name.toLowerCase().includes(q)),
  );
});

function add(slug: string): void {
  emit("update:modelValue", [...props.modelValue, slug].sort());
  query.value = "";
  active.value = 0;
}

function removeTag(slug: string): void {
  emit("update:modelValue", props.modelValue.filter((s) => s !== slug));
}

function onKey(e: KeyboardEvent): void {
  const n = options.value.length;
  if (e.key === "ArrowDown") {
    open.value = true;
    active.value = n ? (active.value + 1) % n : 0;
  } else if (e.key === "ArrowUp") {
    active.value = n ? (active.value - 1 + n) % n : 0;
  } else if (e.key === "Enter") {
    // Enter picks, never submits the surrounding form.
    e.preventDefault();
    const pick = options.value[active.value];
    if (open.value && pick) add(pick.slug);
  } else if (e.key === "Escape") {
    open.value = false;
  } else if (e.key === "Backspace" && !query.value && chosen.value.length) {
    removeTag(chosen.value[chosen.value.length - 1].slug);
    return;
  } else return;
  e.preventDefault();
}

function onInput(): void {
  open.value = true;
  active.value = 0;
}
</script>

<template>
  <div class="relative flex flex-col gap-1.5">
    <div class="flex flex-wrap items-center gap-1">
      <TagChip v-for="t in chosen" :key="t.slug" :tag="t">
        {{ t.name }}
        <button
          v-if="!disabled"
          type="button"
          class="ml-1 opacity-70 hover:opacity-100"
          :aria-label="`remove tag ${t.name}`"
          @click="removeTag(t.slug)"
        >&times;</button>
      </TagChip>
      <span v-if="chosen.length === 0" class="text-xs text-ink-faint">no tags</span>
    </div>
    <template v-if="!disabled">
      <input
        v-model="query"
        :class="fieldClass + ' max-w-64'"
        :placeholder="store.items.length ? 'add a tag…' : 'no tags in the store yet'"
        :disabled="store.items.length === 0"
        role="combobox"
        :aria-expanded="open && options.length > 0"
        :aria-controls="listId"
        aria-autocomplete="list"
        @focus="open = true"
        @blur="open = false"
        @input="onInput"
        @keydown="onKey"
      />
      <ul
        v-if="open && options.length > 0"
        :id="listId"
        role="listbox"
        class="absolute top-full z-20 mt-1 max-h-60 w-64 overflow-y-auto border border-border-strong bg-surface-raised py-1 shadow-lg"
      >
        <li
          v-for="(t, i) in options"
          :key="t.slug"
          role="option"
          :aria-selected="i === active"
          class="flex cursor-pointer items-center gap-2 px-2 py-1 text-xs"
          :class="i === active ? 'bg-surface' : ''"
          @mousedown.prevent="add(t.slug)"
          @mouseenter="active = i"
        >
          <TagChip :tag="t" />
          <span v-if="t.name !== t.slug" class="font-mono text-ink-faint">{{ t.slug }}</span>
        </li>
      </ul>
      <p v-if="store.items.length === 0" class="text-xs text-ink-faint">
        An admin creates tags on the <RouterLink to="/tags" class="text-read hover:underline">Tags</RouterLink> page.
      </p>
    </template>
  </div>
</template>
