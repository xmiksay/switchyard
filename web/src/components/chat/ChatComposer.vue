<script setup lang="ts">
// The message box of a session (Fáze 8): a message to a live session is queued after its
// current turn; to an ended one it continues the session as a new run (Rozhodnutí 8/Q3).
import { computed, ref } from "vue";
import type { SessionView } from "@/api";
import { primaryButtonClass, textareaClass } from "@/lib/formStyle";

const props = defineProps<{ session: SessionView; sending: boolean }>();
const emit = defineEmits<{ send: [text: string] }>();
const text = ref("");
const ended = computed(() => props.session.phase === "ended");
const resumable = computed(() => Boolean(props.session.resumable_until) && !props.session.draft);
const blocked = computed(() => !props.session.can_write || (ended.value && !resumable.value));

function submit(): void {
  const t = text.value.trim();
  if (!t || blocked.value) return;
  emit("send", t);
}

/** The parent clears the box once the message is accepted, so a refused one keeps its text. */
function clear(): void {
  text.value = "";
}
defineExpose({ clear });
</script>

<template>
  <form class="flex flex-col gap-2" @submit.prevent="submit">
    <textarea
      v-model="text"
      rows="3"
      :disabled="blocked"
      :placeholder="blocked ? (session.can_write ? 'this session cannot continue' : 'you may read, not write') : 'message'"
      :class="textareaClass"
      @keydown.ctrl.enter="submit"
    />
    <div class="flex items-center gap-3">
      <button type="submit" :disabled="blocked || sending" :class="primaryButtonClass">
        {{ ended ? "send and continue" : "send" }}
      </button>
      <span v-if="session.phase === 'working'" class="text-xs text-ink-faint">the agent works: a message waits for its turn's end</span>
    </div>
  </form>
</template>
