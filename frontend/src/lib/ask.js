// «Are you sure?», in the page. The browser's own never shows in the view of macOS and iOS, which answers no by itself.
import { writable } from 'svelte/store';

/** What is being asked: {text, yes, answer}. AskDialog.svelte shows it. */
export const question = writable(null);

/** Whether the person presses `yes`, the name of what would be done. Another question answers no to the one before. */
export const sure = (text, yes) => new Promise(answer => question.update(before => { before?.answer(false); return {text, yes, answer}; }));
