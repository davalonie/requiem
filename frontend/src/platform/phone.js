// The first thing the page asks the phone (com.requiem.app.web.MainActivity, src-tauri/src/phone), before any other line reads what it kept:
// whether somebody is signed in, and whether what is kept here belongs to another account.
const phone = ['android', 'ios'].includes(import.meta.env?.MODE) ? JSON.parse(globalThis.RequiemPage.state()) : null;
if (phone?.forget) localStorage.clear();

export const signedIn = !!phone?.signedIn;
