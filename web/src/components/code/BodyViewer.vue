<script setup lang="ts">
// An upstream response body as recorded (#50): the server stores a JSON body parsed and anything
// else as its text, so a string here is a non-JSON body (HTML, XML, plain text) and shows as text;
// a JSON body is data.
import CodeBlock from "./CodeBlock.vue";
import DataViewer from "./DataViewer.vue";

defineProps<{ value: unknown; nullLabel?: string }>();
</script>

<template>
  <CodeBlock v-if="typeof value === 'string'" :code="value" lang="text" />
  <DataViewer v-else :value="value" :null-label="nullLabel" />
</template>
