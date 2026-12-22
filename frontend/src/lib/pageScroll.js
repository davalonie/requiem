// Pages opened inside a section share its scroll: each opens at its top, and going back finds the one before where it was.
import {tick} from 'svelte';

/** Tell the returned function how many pages are open, each time that changes and before they are drawn. */
export function pageScroll(scroller = () => document.getElementById('view')) {
  const places = [];
  let depth = 0;
  return async open => {
    if (open === depth) return;
    const deeper = open > depth, view = scroller();
    if (deeper) places[depth] = view?.scrollTop || 0;
    depth = open;
    await tick();
    if (view && depth === open) view.scrollTop = deeper ? 0 : places[open] || 0;
  };
}
