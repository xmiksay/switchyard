<script setup lang="ts">
// Create or edit one tag of the store (#53, admin only). The slug is fixed once created; only
// the background colour is chosen — the text colour follows from it (`lib/tagColor`), shown live.
import { computed, ref } from "vue";
import { errorMessages } from "@/api";
import type { Tag } from "@/api";
import { useTagsStore } from "@/stores/tags";
import { slugError } from "@/lib/slug";
import { checkboxClass, fieldClass, ghostButtonClass, primaryButtonClass, textareaClass } from "@/lib/formStyle";
import FormField from "@/components/form/FormField.vue";
import ValidationErrors from "@/components/form/ValidationErrors.vue";
import TagChip from "./TagChip.vue";

const props = defineProps<{ tag?: Tag }>();
const emit = defineEmits<{ done: []; cancel: [] }>();
const store = useTagsStore();

const slug = ref(props.tag?.slug ?? "");
const name = ref(props.tag?.name ?? "");
const description = ref(props.tag?.description ?? "");
const useColor = ref(props.tag?.color != null);
const color = ref(props.tag?.color ?? "#22d3ee");
const errors = ref<string[]>([]);
const busy = ref(false);

const slugProblem = computed(() => (props.tag ? null : slugError(slug.value)));
const preview = computed<Tag>(() => ({
  slug: slug.value || "tag",
  name: name.value.trim() || slug.value || "tag",
  description: description.value,
  color: useColor.value ? color.value : null,
}));

async function submit(): Promise<void> {
  if (slugProblem.value) return;
  busy.value = true;
  errors.value = [];
  const body = { name: name.value.trim() || undefined, description: description.value, color: useColor.value ? color.value : null };
  try {
    if (props.tag) await store.update(props.tag.slug, body);
    else await store.create(slug.value, body);
    emit("done");
  } catch (e) {
    errors.value = errorMessages(e);
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <form class="flex flex-col gap-4" @submit.prevent="submit">
    <ValidationErrors :errors="errors" />
    <FormField v-if="!tag" label="slug" required :errors="slugProblem && slug ? [slugProblem] : []">
      <input v-model="slug" class="max-w-64 font-mono" :class="fieldClass" placeholder="crm" />
    </FormField>
    <FormField label="name" help="Shown on the chip; the slug when empty. At most 64 characters.">
      <input v-model="name" maxlength="64" class="max-w-64" :class="fieldClass" />
    </FormField>
    <FormField label="description" help="The chip's tooltip.">
      <textarea v-model="description" rows="2" maxlength="1000" :class="textareaClass" />
    </FormField>
    <FormField label="colour" help="The background; black or white text follows from it, whichever reads better.">
      <div class="flex items-center gap-3">
        <label class="flex items-center gap-2 text-xs text-ink-dim">
          <input v-model="useColor" type="checkbox" :class="checkboxClass" />
          own colour
        </label>
        <input v-if="useColor" v-model="color" type="color" aria-label="background colour" class="h-7 w-12 cursor-pointer border border-border-strong bg-surface" />
        <span v-if="useColor" class="font-mono text-xs text-ink-faint">{{ color }}</span>
        <span class="text-xs text-ink-faint">preview</span>
        <TagChip :tag="preview" />
      </div>
    </FormField>
    <div class="flex gap-3">
      <button type="submit" :class="primaryButtonClass" :disabled="busy || !!slugProblem">{{ busy ? "saving…" : tag ? "save" : "create" }}</button>
      <button type="button" :class="ghostButtonClass" @click="emit('cancel')">cancel</button>
    </div>
  </form>
</template>
