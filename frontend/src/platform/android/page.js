// The first thing the page asks the phone (com.requiem.app.web.MainActivity), before any other line reads what it kept:
// whether somebody is signed in, and whether what is kept here belongs to another account.
const phone = import.meta.env?.MODE === 'android' ? JSON.parse(globalThis.RequiemPage.state()) : null;
if (phone?.forget) localStorage.clear();

export const signedIn = !!phone?.signedIn;
