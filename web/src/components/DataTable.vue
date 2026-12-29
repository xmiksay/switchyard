<script setup lang="ts" generic="T extends object">
// A plain data table: columns declare what to show, the parent supplies a per-column scoped
// slot (`#cell-<key>`) when a raw stringified value isn't enough (status pills, links, tags).
// Loading/empty/error states are deliberately NOT handled here — every list view wraps this with
// its own `LoadingState`/`EmptyState`/`ErrorState` around the store's own flags, so this stays a
// pure renderer reusable for definitions, runs, or anything else with rows and columns.
//
// `T extends object` (not `Record<string, unknown>`) so a caller can pass a concrete DTO
// interface as-is — TS interfaces without their own index signature aren't structurally
// assignable to an indexed type, even when every property matches. The dynamic `row[key]` lookup
// this needs is confined to `cell()` below instead.
import { useRouter } from "vue-router";
import type { Column } from "@/lib/table";

// `rowTo` names where a row leads (a route path, `null` for a row that leads nowhere). A row that
// leads somewhere opens like a link: Enter or Space on the focused row, and Ctrl/⌘/Shift-click or
// a middle click opens it in a new tab. The row keeps its own role (a `role=link` with an
// `aria-label` would replace its cells with that name for a screen reader): its first cell carries
// a real, visually hidden link for assistive technology instead. A table nobody opens rows of does
// not look clickable.
const props = defineProps<{
  columns: Column[];
  rows: T[];
  rowKey: (row: T) => string;
  rowTo?: (row: T) => string | null;
  /** The text of a row's link for assistive technology; `open <row key>` when absent. */
  rowLabel?: (row: T) => string;
  /** Extra classes for a row (a highlight). */
  rowClass?: (row: T) => string;
}>();

// Composables run unconditionally; a component test may mount a table without a router, where this
// is undefined and only matters to a table whose rows lead somewhere.
const router = useRouter() as ReturnType<typeof useRouter> | undefined;

function target(row: T): string | null {
  return props.rowTo?.(row) ?? null;
}

function open(row: T, e: MouseEvent | KeyboardEvent): void {
  const to = target(row);
  if (!to || !router) return;
  // A link or button inside the row does its own thing.
  if (e.target instanceof Element && e.target.closest("a, button, input, select, textarea")) return;
  const newTab = e instanceof MouseEvent && (e.ctrlKey || e.metaKey || e.shiftKey || e.button === 1);
  if (newTab) window.open(router.resolve(to).href, "_blank", "noopener");
  else void router.push(to);
}

function cell(row: T, key: string): unknown {
  return (row as Record<string, unknown>)[key];
}
</script>

<template>
  <div class="overflow-x-auto border border-border">
    <table class="w-full border-collapse text-left text-sm">
      <thead>
        <tr class="border-b border-border bg-surface-raised">
          <th
            v-for="col in columns"
            :key="col.key"
            class="px-3 py-2 text-[11px] font-medium tracking-[0.1em] text-ink-faint uppercase"
            :class="col.class"
          >
            {{ col.label }}
          </th>
        </tr>
      </thead>
      <tbody>
        <tr
          v-for="row in rows"
          :key="rowKey(row)"
          class="border-b border-border last:border-b-0"
          :class="[target(row) ? 'cursor-pointer hover:bg-surface-raised focus:bg-surface-raised focus:outline-none' : '', rowClass?.(row) ?? '']"
          :tabindex="target(row) ? 0 : undefined"
          @click="open(row, $event)"
          @auxclick="$event.button === 1 && open(row, $event)"
          @keydown.enter.self="open(row, $event)"
          @keydown.space.self.prevent="open(row, $event)"
        >
          <td v-for="(col, c) in columns" :key="col.key" class="px-3 py-2 align-top" :class="col.class">
            <!-- Out of the tab order: the row itself is the keyboard stop. -->
            <RouterLink v-if="c === 0 && router && target(row)" :to="target(row)!" tabindex="-1" class="sr-only">
              {{ rowLabel?.(row) ?? `open ${rowKey(row)}` }}
            </RouterLink>
            <slot :name="`cell-${col.key}`" :row="row" :value="cell(row, col.key)">
              {{ cell(row, col.key) }}
            </slot>
          </td>
        </tr>
      </tbody>
    </table>
  </div>
</template>
