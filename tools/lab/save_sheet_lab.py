"""«Guardar en una playlist» in a real browser, with a real Navidrome and a connection that fails.

    cargo build --locked -p requiem-server
    PLAYWRIGHT_BROWSERS_PATH=... ../../.venv/bin/python save_sheet_lab.py [chromium|webkit] [folder for pictures]

Each tick says how the song must end up, so cutting the connection, losing an answer or closing the page half way
leaves every playlist with the song once. Prints the checks and exits non-zero when one fails.
"""
from __future__ import annotations

import json
import sys
import time
import traceback
from pathlib import Path

from library_lab import Report, wait
from playwright.sync_api import sync_playwright
from real_stack import PASSWORD, Proxy, Stack, Vite

SONGS = {"marea": ("Marea", "Faro Sur"), "brisa": ("Brisa", "Faro Sur"), "orilla": (
    "Canción de la orilla del mar (versión larga en directo desde el Teatro Principal)", "Faro Sur, Lúa Norte")}
OPEN = "async t => { (await import('/src/lib/saveSong.js')).saveSheet.set(t); }"


def main(argv: list[str]) -> int:
    engine, pictures = argv[0] if argv else "chromium", Path(argv[1]) if len(argv) > 1 else None
    report = Report()
    lab = Stack(SONGS)
    with Vite() as vite, sync_playwright() as play:
        proxy = Proxy(lab.port, vite.port)
        lab.origin = proxy.base
        with lab:
            try:
                check_all(lab, proxy, getattr(play, engine).launch(), engine, pictures, report)
            except Exception as error:  # A crash is a failed run, reported with what passed before it.
                report.check("the lab ran to the end", False, f"{type(error).__name__}: {error} {traceback.format_exc()[-900:]}")
    print(json.dumps({"checks": report.checks, "measures": report.measures}, ensure_ascii=False, indent=1))
    return 1 if report.failed else 0


def check_all(lab, proxy, browser, engine, pictures, report) -> None:
    check = report.check
    lab.people("ana", "bruno")
    ids = lab.save("ana", *SONGS)
    lab.save("bruno", "marea")
    made = {name: lab.sub("ana", "createPlaylist", name=name)["playlist"]["id"]
            for name in ("Mareas", "Cena con amigos", "Para conducir de noche", "Se borra")}
    mixed = lab.call("ana", "POST", "/api/mixed-playlists", json={"name": "De las dos", "revision": 0, "items": []}).json()["id"]
    def person(name: str, width=390, height=844, language="es-ES", state=None):
        context = browser.new_context(locale=language, viewport={"width": width, "height": height}, device_scale_factor=2,
                                      has_touch=width < 600, storage_state=state)
        page = context.new_page()
        page.goto(proxy.base)
        if state:
            page.wait_for_selector("#view", timeout=15000)
        else:
            enter(page, name)
        return context, page

    def enter(page, name):
        page.locator("input[type=password]").wait_for(timeout=20000)
        page.locator("input").first.fill(name)
        page.locator("input[type=password]").fill(PASSWORD.format(name))
        page.locator("button[type=submit], form button").first.click()
        try:
            page.wait_for_selector("#view", timeout=15000)
        except Exception:
            print(page.locator("body").inner_text()[:500], [w for w, _ in proxy.seen if "/api" in w][-12:], file=sys.stderr)
            raise

    def find(page, track):
        """What the + of the player and «Añadir a una playlist» do."""
        page.evaluate(OPEN, track)
        page.locator("section.sheet").wait_for(timeout=5000)

    def song(key):
        title, artist = SONGS[key]
        return {"id": ids[key], "title": title, "artist": artist, "duration": 40}

    def video(key, title):
        return {"id": f"preview|{key}", "title": title, "artist": "Ola Lenta", "duration": None, "_previewUrl": f"/api/preview/{key}"}

    def row(page, name):
        return page.get_by_role("checkbox", name=name, exact=True)

    def ticked(page, name):
        return row(page, name).get_attribute("aria-checked") == "true"

    def shows(page, text):
        page.locator("section.sheet").get_by_text(text).first.wait_for(timeout=8000)
        return True

    def holds(name, titles, who="ana"):
        ok = wait(lambda: lab.playlists(who).get(name) == titles, 20, 0.2)
        return ok, lab.playlists(who).get(name)

    def close(page):
        page.keyboard.press("Escape")
        page.locator("section.sheet").wait_for(state="detached", timeout=3000)

    context, page = person("ana")
    # 1. A tick is there at once and the sheet can go.
    find(page, song("marea"))
    row(page, "Mareas").wait_for()
    wait(lambda: page.locator(".tick.unknown").count() == 0, 5, 0.05)
    # In the touch itself, before any timer: how soon it is painted depends on the browser, and is only noted.
    now, report.measures["painted_ms"] = page.evaluate("""async () => { const row = document.querySelector('[role=checkbox][aria-label="Mareas"]'), began = performance.now();
        row.click(); await Promise.resolve(); await Promise.resolve(); const now = row.getAttribute('aria-checked') === 'true';
        await new Promise(requestAnimationFrame); return [now, Math.round(performance.now() - began)]; }""")
    # How far the search text is from the middle of its box, here and with the styles of the Android app on top.
    off = page.evaluate("""() => ['', 'android'].map(style => { if (style) document.documentElement.classList.add(style);
        const middle = e => { const r = e.getBoundingClientRect(); return r.y + r.height / 2; }, input = document.querySelector('section.sheet input[type=search]');
        const far = [input, input.parentElement.querySelector('i')].map(e => Math.abs(middle(e) - middle(input.parentElement)));
        if (style) document.documentElement.classList.remove(style); return Math.round(10 * Math.max(...far)) / 10; })""")
    check("the search text is in the middle of its box, also on Android", max(off) <= 0.5, off)
    close(page)
    check("the tick changes at once and the sheet closes", now)
    check("the song is saved behind", *holds("Mareas", ["Marea"]))
    find(page, song("marea"))
    check("it opens again with the tick", wait(lambda: ticked(page, "Mareas"), 5, 0.1))
    # 2. Favourites and a list Requiem keeps.
    row(page, "Tus favoritos").click()
    row(page, "De las dos").click()
    check("favourites", wait(lambda: any(s["id"] == ids["marea"] for s in lab.sub("ana", "getStarred2").get("starred2", {}).get("song", [])), 10, 0.2))
    check("a list Requiem keeps", wait(lambda: len(lab.call("ana", "GET", f"/api/mixed-playlists/{mixed}").json()["items"]) == 1, 10, 0.2))
    # 3. Two answers lost: the same thing is said again and nothing is twice.
    lost = f"PUT /api/playlists/{made['Cena con amigos']}"
    proxy.lose[lost] = 99
    row(page, "Cena con amigos").click()
    check("says it is waiting after a lost answer", shows(page, "Se guardará al volver la conexión"))
    proxy.lose[lost] = 0
    check("answers that are lost leave the song once", *holds("Cena con amigos", ["Marea"]))
    sent = [b for w, b in proxy.seen if w.startswith(f"PUT /api/playlists/{made['Cena con amigos']}")]
    wait(lambda: page.get_by_text("Se guardará al volver").count() == 0, 15, 0.1)
    report.measures["sent_until_answered"] = len([1 for w, _ in proxy.seen if w.startswith(f"PUT /api/playlists/{made['Cena con amigos']}")])
    check("nothing is left waiting", page.evaluate("Object.keys(localStorage).filter(k => k.startsWith('requiem:por-guardar')).length") == 0, sent)
    # 4. Nobody answers: it is kept, the page is closed, and another one sends it.
    proxy.down = True
    row(page, "Para conducir de noche").click()
    row(page, "Mareas").click()
    check("without a connection the ticks change", ticked(page, "Para conducir de noche") and not ticked(page, "Mareas"))
    check("and say what will happen", shows(page, "Se guardará al volver la conexión") and shows(page, "Se quitará al volver la conexión"))
    close(page)
    find(page, song("marea"))
    check("the sheet opens without a connection, with its playlists and changes", ticked(page, "Para conducir de noche") and not ticked(page, "Mareas"))
    page.close()
    proxy.down = False
    before = lab.playlists("ana")
    page = context.new_page()
    page.goto(proxy.base)
    check("nothing had been sent", before["Mareas"] == ["Marea"] and before["Para conducir de noche"] == [], before)
    check("opening Requiem again sends what was added", *holds("Para conducir de noche", ["Marea"]))
    check("and what was taken out", *holds("Mareas", []))
    page.wait_for_selector("#view")
    # 5. A new playlist whose answer is lost.
    proxy.lose["createPlaylist"] = 1
    find(page, song("brisa"))
    page.get_by_role("button", name="Nueva playlist").click()
    page.get_by_placeholder("Nombre de la playlist nueva").fill("Verano en la costa")
    page.get_by_role("button", name="Crear").click()
    check("a new playlist is there at once with the song", ticked(page, "Verano en la costa"))
    check("a lost answer makes it once, with the song", *holds("Verano en la costa", ["Brisa"]))
    check("and only one", sum(n.startswith("Verano en la costa") for n in lab.playlists("ana")) == 1, list(lab.playlists("ana")))
    check("its row follows the real one", wait(lambda: page.get_by_role("checkbox", name="Verano en la costa").count() == 1
          and "1 canción" in page.get_by_role("checkbox", name="Verano en la costa").inner_text(), 10, 0.1))
    # 6. A playlist that somebody deleted meanwhile.
    row(page, "Se borra").wait_for()
    lab.sub("ana", "deletePlaylist", id=made["Se borra"])
    row(page, "Se borra").click()
    check("a deleted playlist takes the tick off and says why", shows(page, "La playlist ya no existe") and not ticked(page, "Se borra"))
    close(page)
    # 7. A song that has to be downloaded.
    find(page, video("slowbrisa01", "Lejos"))
    row(page, "Mareas").click()
    check("a download says «Guardando…»", shows(page, "Guardando…") and ticked(page, "Mareas"))
    row(page, "Cena con amigos").click()
    if pictures:
        page.screenshot(path=str(pictures / f"real-guardando-{engine}.png"))
    close(page)
    check("the downloaded song goes to both, with the sheet closed", *holds("Mareas", ["Lejos"]))
    check("in the other one too", *holds("Cena con amigos", ["Marea", "Lejos"]))
    check("it is downloaded once", (lab.temp / "downloads.log").read_text().split().count("slowbrisa01") == 1)
    # 8. One that cannot be downloaded: in its row, and in a notice when the sheet is closed.
    find(page, video("gonemarea01", "Perdida"))
    row(page, "Mareas").click()
    check("a failed download takes the tick off with its reason", shows(page, "No se pudo descargar la canción") and not ticked(page, "Mareas"))
    if pictures:
        page.screenshot(path=str(pictures / f"real-fallo-{engine}.png"))
    page.get_by_role("button", name="Reintentar").click()
    close(page)
    page.get_by_text("No se ha cambiado «Perdida» en «Mareas»: No se pudo descargar la canción").wait_for(timeout=10000)
    check("with the sheet closed a notice says it, with «Reintentar»", page.get_by_role("button", name="Reintentar").count() == 1)
    # 9. What ana left is hers.
    proxy.down = True
    find(page, song("orilla"))
    row(page, "Mareas").click()
    shows(page, "Se guardará al volver la conexión")
    if pictures:
        page.screenshot(path=str(pictures / f"real-titulo-{engine}.png"))
    close(page)
    # Each account with its own cookie, as after signing out and in, without asking for more sign-ins than are allowed.
    hers, mine = context.cookies(), page.evaluate("localStorage.getItem('requiem.session')")
    page.goto("about:blank")
    context.clear_cookies()
    proxy.down = False
    mark = len(proxy.seen)
    page.goto(proxy.base)
    page.wait_for_timeout(300)
    if page.locator("input[type=password]").count() == 0:
        page.evaluate("localStorage.removeItem('requiem.session')")
        page.goto(proxy.base)
    enter(page, "bruno")
    page.wait_for_timeout(3000)
    writes = [w for w, _ in proxy.seen[mark:] if "/membership" in w and w.startswith("PUT")]
    left = page.evaluate("Object.keys(localStorage).filter(k => k.startsWith('requiem:por-guardar')).length")
    check("another account does not send it, and it is kept", lab.playlists("ana")["Mareas"] == ["Lejos"] and left == 1 and not writes,
          {"sent": writes, "kept": left, "ana": lab.playlists("ana")["Mareas"]})
    page.evaluate("s => localStorage.setItem('requiem.session', s)", mine)
    page.goto("about:blank")
    context.clear_cookies()
    context.add_cookies(hers)
    page.goto(proxy.base)
    page.wait_for_selector("#view", timeout=15000)
    check("it is sent when its owner comes back", *holds("Mareas", ["Lejos", SONGS["orilla"][0]]))
    # 10. Two tabs of the same account and one new playlist.
    proxy.down = True
    find(page, song("brisa"))
    page.get_by_role("button", name="Nueva playlist").click()
    page.get_by_placeholder("Nombre de la playlist nueva").fill("Doble")
    page.get_by_role("button", name="Crear").click()
    shows(page, "Se guardará al volver la conexión")
    proxy.down = False
    other = context.new_page()
    other.goto(proxy.base)
    page.evaluate("dispatchEvent(new Event('online'))")
    holds("Doble", ["Brisa"])
    time.sleep(3)
    doubles = {n: s for n, s in lab.playlists("ana").items() if n.startswith("Doble")}
    check("two tabs make one playlist with the song once", doubles == {"Doble": ["Brisa"]}, doubles)
    if pictures:
        for name, width, height, language in (("movil", 390, 844, "es-ES"), ("escritorio", 1280, 800, "es-ES"), ("movil-en", 360, 640, "en-GB")):
            _, view = person("ana", width, height, language, context.storage_state())
            find(view, song("orilla"))
            view.wait_for_timeout(900)
            view.screenshot(path=str(pictures / f"real-{name}-{engine}.png"))
            box = view.evaluate("""() => { const c = e => { const r = e.getBoundingClientRect(); return r.top + r.height / 2; };
                const s = document.querySelector('section.sheet .search'), t = document.querySelector('section.sheet h2');
                return {icon: c(s.querySelector('i')) - c(s), text: c(s.querySelector('input')) - c(s), cut: t.scrollHeight - t.clientHeight, wide: document.documentElement.scrollWidth - innerWidth}; }""")
            check(f"search centred and title whole ({name})", abs(box["icon"]) < 1 and abs(box["text"]) < 1 and box["cut"] <= 0 and box["wide"] <= 0, box)
    browser.close()


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
