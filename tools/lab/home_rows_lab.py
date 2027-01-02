"""The rows of cards of Inicio and Buscar (#100) in a real browser, with a real Navidrome.

    PLAYWRIGHT_BROWSERS_PATH=... ../../.venv/bin/python home_rows_lab.py [chromium|webkit] [folder for pictures]

With a mouse, with the keyboard and with a finger. Prints the checks and exits non-zero when one fails.
"""
from __future__ import annotations

import json
import sys
from pathlib import Path

from library_lab import Report
from playwright.sync_api import sync_playwright
from real_stack import PASSWORD, Proxy, Stack, Vite

# A word in common, so that a search finds them all; an artist for each, so that each has an album.
ARTISTS = ["Faro Sur", "Faro Norte", "Faro Viejo", "Faro Azul", "Faro Roto", "Faro Ciego", "Faro Alto", "Faro Lento",
           "Faro Verde", "Faro Negro", "Faro Solo", "Faro Gris"]
SONGS = {f"s{n}": (f"Canción {n}", artist, f"Disco {n}") for n, artist in enumerate(ARTISTS)}
ROW = ".frame:has(.shelf:not([aria-hidden]))"
SEEN = "r => { const s = r.querySelector('.shelf'), c = s.lastElementChild.getBoundingClientRect(), b = s.getBoundingClientRect(); return c.right <= b.right + 1 && c.right <= innerWidth + 1; }"


def main(argv: list[str]) -> int:
    engine, pictures = argv[0] if argv else "chromium", Path(argv[1]) if len(argv) > 1 else None
    report = Report()
    check = report.check
    lab = Stack(SONGS)
    with Vite() as vite, sync_playwright() as play:
        proxy = Proxy(lab.port, vite.port)
        lab.origin = proxy.base
        with lab:
            lab.people("ana")
            lab.save("ana", *SONGS)
            browser = getattr(play, engine).launch()

            def person(**kind):
                page = browser.new_context(locale="es-ES", **kind).new_page()
                page.goto(proxy.base)
                page.wait_for_selector("input[type=password]", timeout=20000)
                fields = page.locator("form input")
                fields.nth(0).fill("ana")
                fields.nth(1).fill(PASSWORD.format("ana"))
                fields.nth(1).press("Enter")
                page.wait_for_selector("#view", timeout=20000)
                return page

            def rows(page):
                """Each row with more cards than fit."""
                page.locator(ROW + ":visible").first.wait_for(timeout=20000)
                page.wait_for_timeout(1500)
                return [r for r in page.locator(ROW + ":visible").all() if r.evaluate("r => { const s = r.querySelector('.shelf'); return s.scrollWidth > s.clientWidth + 1; }")]

            def to_the_end(page, row, press):
                presses = 0
                while row.locator(".on").count() and presses < 20:
                    press(row.locator(".on"))
                    page.wait_for_timeout(700)
                    presses += 1
                return presses

            page = person(viewport={"width": 1180, "height": 780})
            page.locator("#view").wait_for()
            for where in ("Inicio", "Buscar"):
                if where == "Buscar":
                    page.get_by_role("button", name="Buscar", exact=True).first.click()
                    page.locator("#view input").first.fill("faro")
                found = rows(page)
                check(f"{where}: there are rows with more cards than fit", len(found) > 0)
                for row in found:
                    name = row.locator(".on").get_attribute("aria-label")
                    row.scroll_into_view_if_needed()
                    check(f"{where}: «{name}» begins with one arrow", row.locator(".on").is_visible() and not row.locator(".back").count())
                    if pictures:
                        page.screenshot(path=str(pictures / f"{engine}-{where}.png"))
                    presses = to_the_end(page, row, lambda arrow: arrow.click())
                    check(f"{where}: the mouse reaches its last card", row.evaluate(SEEN) and row.locator(".back").is_visible(), presses)
                    row.locator(".back").focus()
                    while row.locator(".back").count():
                        page.keyboard.press("Enter")
                        page.wait_for_timeout(700)
                    check(f"{where}: and the keyboard goes back", row.evaluate("r => r.querySelector('.shelf').scrollLeft <= 1 && document.activeElement.classList.contains('on')"))

            phone = person(viewport={"width": 390, "height": 844}, has_touch=True, is_mobile=True)
            row = rows(phone)[0]
            check("a phone has no arrows", not row.locator(".arrow:visible").count())
            browser.close()
    print(json.dumps({"checks": report.checks, "measures": report.measures}, ensure_ascii=False, indent=1))
    return 1 if report.failed else 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
