"""Compare Verify-NotePins -SplitSolid captures to live V2. Optional tooling: Pillow, Playwright + Edge."""
import argparse
from io import BytesIO
from pathlib import Path

from PIL import Image, ImageChops
from playwright.sync_api import sync_playwright

PROTOTYPE = Path(__file__).resolve().parents[2] / "prototype/iGo-v2.html"
CASES = {"B": "03-restored", "A": "02-tab", "note": "00-body"}


def reference(browser, state):
    page = browser.new_page(viewport={"width": 1440, "height": 960}, device_scale_factor=1)
    page.add_init_script(f'localStorage.setItem("igo.prototype.v2.pinStyle","{state}")')
    page.goto(PROTOTYPE.as_uri() + ("#note" if state == "note" else "#pin"))
    page.wait_for_timeout(450)
    # Only match fixture content, media availability and the user's frost preference.
    page.evaluate("""() => {
        document.documentElement.dataset.frost = "off";
        document.querySelector(".pin-label").textContent = "下午三点核对发布清单";
        document.querySelector("#note-editor").innerHTML = "<p>下午三点核对发布清单</p>";
    }""")
    if state == "note":
        page.locator("#note-editor").dispatch_event("input")
    page.locator("#media").evaluate("el => el.hidden = true")
    page.wait_for_timeout(350)
    area = page.locator("#launcher").bounding_box()
    if state != "note":
        top = page.locator("#pin-strip").bounding_box()["y"]
        area["height"] += area["y"] - top
        area["y"] = top
    image = Image.open(BytesIO(page.screenshot(clip=area))).convert("RGB")
    page.close()
    return image


def regions(state, height):
    y = 0 if state == "note" else height - 60
    yield "logo", (11, y + 8, 51, y + 47)
    yield "header", (56, y + 8, 307, y + 47)
    if state == "note":
        yield "copy", (536, 8, 636, 52)
        yield "detach", (530, 64, 636, 88)
        yield "body", (8, 98, 265, 142)
        yield "modes", (451, 397, 627, 425)
        yield "tools", (14, 63, 297, 89)
    else:
        x = 140 if state == "B" else 16
        yield "pin", (x + 5, 3, x + 34, 36)
        yield "label", (x + 36, 3, x + 260, 28)
        yield "underline", (x + 36, 27, x + 260, 33)


def bounds(pic, name):
    r, g, b = pic.split()
    if name == "underline":
        mask = ImageChops.subtract(r, g).point(lambda v: 255 if v > 45 else 0)
    elif name == "logo":
        mask = ImageChops.subtract(b, r).point(lambda v: 255 if v > 45 else 0)
    else:
        mask = ImageChops.lighter(ImageChops.lighter(r, g), b).point(lambda v: 255 if v < 216 else 0)
    return mask.getbbox()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("captures", type=Path, help="Windows 96 DPI, light theme, -SplitSolid output")
    parser.add_argument("--strict", action="store_true", help="Fail on any RGB difference inside measured regions")
    args = parser.parse_args()
    errors = []
    with sync_playwright() as driver:
        browser = driver.chromium.launch(channel="msedge")
        for state, filename in CASES.items():
            ref = reference(browser, state)
            native = Image.open(args.captures / (filename + ".png")).convert("RGB")
            ref.save(args.captures / ("reference-" + state + ".png"))
            if ref.size != native.size:
                errors.append(f"{state} size {ref.size} vs {native.size}")
                continue
            for name, box in regions(state, ref.height):
                a, b = ref.crop(box), native.crop(box)
                ab, bb = bounds(a, name), bounds(b, name)
                delta = ImageChops.difference(a, b)
                r, g, blue = delta.split()
                changes = a.width * a.height - ImageChops.lighter(ImageChops.lighter(r, g), blue).histogram()[0]
                print(f"{state}/{name} reference={ab} native={bb} RGB-different={changes}/{a.width*b.height}")
                if not ab or ab != bb or (args.strict and changes):
                    errors.append(f"{state}/{name}")
        browser.close()
    if errors:
        raise SystemExit("Differences: " + ", ".join(errors))


if __name__ == "__main__":
    main()
