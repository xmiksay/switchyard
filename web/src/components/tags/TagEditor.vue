<script setup lang="ts">
// An object's tags shown in place, retagged in place (#53): a retag is no draft — it applies at
// once, even on a space object — so a detail view or a list row offers it beside the chips. Only
// when `lib/scope::canTag` allows (that kind's write rule); the server enforces it anyway.
import { computed, ref } from "vue";
import { errorMessage, tagsApi } from "@/api";
import type { ScopeKind, TagKind } from "@/api";
import { invalidateLists } from "@/lib/freshness";
import { canTag } from "@/lib/scope";
import { useSessionStore } from "@/stores/session";
import { ghostButtonClass, primaryButtonClass } from "@/lib/formStyle";
import TagChips from "./TagChips.vue";
import TagPicker from "./TagPicker.vue";

/** `item`: whose object it is — scope and owner (none: a space object, like hooks and schedules). */
const props = defineProps<{
  kind: TagKind;
  objectKey: string;
  tags?: readonly string[];
  item: { scope?: ScopeKind; owner_id?: string | null };
}>();
const emit = defineEmits<{ saved: [string[]] }>();
const session = useSessionStore();
const editable = computed(() => canTag(session.me, props.kind, props.item));

const editing = ref(false);
const draft = ref<string[]>([]);
const busy = ref(false);
const error = ref<string | null>(null);

function start(): void {
  draft.value = [...(props.tags ?? [])];
  error.value = null;
  editing.value = true;
}

async function save(): Promise<void> {
  busy.value = true;
  error.value = null;
  try {
    const { tags } = await tagsApi.assign(props.kind, props.objectKey, draft.value);
    editing.value = false;
    invalidateLists();
    emit("saved", tags);
  } catch (e) {
    error.value = errorMessage(e);
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <!-- `.stop`: a click inside never opens the row this editor may sit in. -->
  <div v-if="editing" class="flex flex-col gap-2" @click.stop>
    <TagPicker v-model="draft" />
    <div class="flex gap-2">
      <button type="button" :class="primaryButtonClass" :disabled="busy" @click="save">{{ busy ? "saving…" : "save tags" }}</button>
      <button type="button" :class="ghostButtonClass" :disabled="busy" @click="editing = false">cancel</button>
    </div>
    <p v-if="error" class="text-xs text-error">{{ error }}</p>
  </div>
  <span v-else class="inline-flex flex-wrap items-center gap-2">
    <TagChips :tags="tags" />
    <button
      v-if="editable"
      type="button"
      class="text-[11px] tracking-wide text-ink-faint uppercase hover:text-read"
      :aria-label="`edit tags of ${objectKey}`"
      @click.stop="start"
    >edit</button>
  </span>
</template>
