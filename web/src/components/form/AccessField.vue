<script setup lang="ts">
// The declared access of a script or command (#52). `read` is the definer's claim, which the
// approver checks by reading the code; the runtime holds a read run to it.
import type { Access } from "@/api";
import FormField from "@/components/form/FormField.vue";
import { fieldClass } from "@/lib/formStyle";

const props = defineProps<{ kind: "script" | "command" }>();
const access = defineModel<Access>({ required: true });
</script>

<template>
  <FormField label="access" required>
    <select v-model="access" class="max-w-48" :class="fieldClass">
      <option value="write">write</option>
      <option value="read">read</option>
    </select>
    <p class="text-xs text-ink-faint">
      <template v-if="props.kind === 'script'">
        <code>read</code> is your claim that this script changes nothing — the approver checks it in the source. A read
        script may call no write method, command or endpoint tool, and no agent at all.
      </template>
      <template v-else>
        <code>read</code> is your claim that this command changes nothing (<code>uname</code>, <code>dig</code>, …) —
        the approver checks it in the shell lines. A read endpoint lists only read commands.
      </template>
    </p>
  </FormField>
</template>
