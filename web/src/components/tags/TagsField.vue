<script setup lang="ts">
// The tags row of a definition form (#53): existing tags only, saved after the definition.
import FormField from "@/components/form/FormField.vue";
import TagPicker from "./TagPicker.vue";

const model = defineModel<string[]>({ required: true });
</script>

<template>
  <FormField label="tags" help="Labels for orientation — not part of the definition: they apply at once, no draft.">
    <TagPicker v-model="model" />
  </FormField>
</template>
