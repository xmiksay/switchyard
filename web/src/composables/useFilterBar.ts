// The filter bar's state and keyboard (#80), over a `ListFilter`: the text being typed, the
// dropdown (open, the active option) and the token being edited. Parsing and what is offered are
// `lib/filterTokens`; the view is `components/filters/FilterBar`.
//
// Keys in the box: ArrowDown/ArrowUp move through the options (ArrowDown opens a closed list),
// Enter picks the active one — a key completes to `key:`, a value becomes a token — Escape closes
// the list (while editing: cancels the edit, restoring the token and the text), Backspace in an
// empty box removes the last token. A token is edited by clicking it (Enter or Space on its focused
// button): the box takes `key:value` and offers the key's values, the current one active; picking
// one replaces the token in place, Escape or leaving the box restores it.
import { computed, ref, watch } from "vue";
import type { ListFilter } from "./useListFilter";
import { barFacets, parseText, suggest, withKey, withToken, type Suggestion } from "@/lib/filterTokens";

interface EditState {
  index: number;
  /** The free text the box held before the edit, given back when it ends. */
  stash: string;
  /** The value is still the token's own: every value is offered, not only matching ones. */
  pristine: boolean;
}

export function useFilterBar(filter: () => ListFilter) {
  const text = ref(filter().q);
  const focused = ref(false);
  const open = ref(false);
  const active = ref(-1);
  const editing = ref<EditState | null>(null);

  // While the box has focus it owns the text: a `router.replace` lands a tick later, and syncing
  // back mid-typing would overwrite keys typed meanwhile.
  watch(
    () => filter().q,
    (q) => {
      if (!focused.value && !editing.value) text.value = q;
    },
  );

  const tokens = computed(() => filter().tokens);
  const facets = computed(() => barFacets(filter().facets, tokens.value));
  const keys = computed(() => facets.value.map((f) => f.key));
  const draft = computed(() => parseText(text.value, keys.value));
  const options = computed<Suggestion[]>(() => suggest(draft.value, facets.value, tokens.value, editing.value));
  /** The key whose values are offered has more on the server than it answered. */
  const truncated = computed(() => !!draft.value.key && !!facets.value.find((f) => f.key === draft.value.key)?.truncated);
  const expanded = computed(() => open.value && (options.value.length > 0 || draft.value.key !== null));

  /** A value list starts on its first option (Enter picks it); a key list on none, so Enter in
   * free text picks nothing. */
  function resetActive(): void {
    const first = options.value[0];
    if (editing.value?.pristine) {
      const own = tokens.value[editing.value.index];
      active.value = options.value.findIndex((o) => o.kind === "value" && o.value === own?.value);
    } else active.value = first?.kind === "value" ? 0 : -1;
  }

  // Options move under the active one too (an open facet's values arrive, a refresh answers
  // fewer): out of range, or a value list with none active (it reset while empty), starts again.
  watch(options, (next) => {
    if (active.value >= next.length || (active.value < 0 && next[0]?.kind === "value")) resetActive();
  });

  function input(value: string): void {
    text.value = value;
    open.value = true;
    if (editing.value) editing.value.pristine = false;
    else if (filter().text) filter().setQ(draft.value.q);
    resetActive();
  }

  function endEdit(): void {
    if (!editing.value) return;
    text.value = editing.value.stash;
    editing.value = null;
  }

  function pick(o: Suggestion): void {
    if (o.kind === "key") {
      text.value = withKey(text.value, o.key);
      open.value = true;
      // The half-typed word that became the key is no longer part of the search.
      if (!editing.value && filter().text) filter().setQ(draft.value.q);
      resetActive();
      return;
    }
    const at = editing.value?.index ?? null;
    const q = editing.value ? parseText(editing.value.stash, keys.value).q : draft.value.q;
    filter().apply(withToken(tokens.value, { key: o.key, value: o.value }, facets.value, at), q.trim());
    editing.value = null;
    text.value = filter().text ? q : "";
    open.value = false;
    active.value = -1;
  }

  function remove(index: number): void {
    filter().apply(
      tokens.value.filter((_, i) => i !== index),
      filter().q,
    );
  }

  /** Opens token `index` for editing in the box (the view focuses it). */
  function startEdit(index: number): void {
    const t = tokens.value[index];
    if (!t) return;
    const stash = editing.value ? editing.value.stash : text.value;
    editing.value = { index, stash, pristine: true };
    text.value = `${t.key}:${t.value}`;
    open.value = true;
    resetActive();
  }

  function cancel(): void {
    endEdit();
    open.value = false;
    active.value = -1;
  }

  function keydown(e: KeyboardEvent): void {
    const n = options.value.length;
    if (e.key === "ArrowDown") {
      if (!open.value) {
        open.value = true;
        resetActive();
      } else if (n) active.value = (active.value + 1) % n;
    } else if (e.key === "ArrowUp") {
      if (n) active.value = active.value <= 0 ? n - 1 : active.value - 1;
    } else if (e.key === "Enter") {
      const o = open.value ? options.value[active.value] : undefined;
      if (o) pick(o);
    } else if (e.key === "Escape") {
      if (!editing.value && !expanded.value) return;
      cancel();
    } else if (e.key === "Backspace" && text.value === "" && !editing.value && tokens.value.length) {
      remove(tokens.value.length - 1);
    } else return;
    e.preventDefault();
  }

  function focus(): void {
    focused.value = true;
    open.value = true;
    if (active.value >= options.value.length) resetActive();
  }

  /** Leaving the box closes the list and ends an edit unchanged; picking with the mouse keeps
   * the focus (the options take no focus on mousedown). */
  function blur(): void {
    focused.value = false;
    cancel();
  }

  return { text, open: expanded, active, editing, tokens, facets, options, truncated, draft, input, pick, remove, startEdit, cancel, keydown, focus, blur };
}
