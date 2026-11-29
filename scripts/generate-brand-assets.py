#!/usr/bin/env python3
"""
OrderiX v5.0.0 Brand Asset Pack Generator
Palette: Deep Teal (#0F766E / #134E4A) + Copper/Amber (#B45309 / #D97706)
Generates SVG logos, Windows .ico, Linux PNGs, Android adaptive icons & splash screens.
"""
import os
import subprocess
from pathlib import Path
from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parent.parent

TEAL_DARK = "#0B3B37"
TEAL_PRIMARY = "#0F766E"
TEAL_LIGHT = "#14B8A6"
AMBER_COPPER = "#B45309"
AMBER_GOLD = "#F59E0B"
CREAM_TEXT = "#F8FAFC"

POS_SVG = f"""<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 512 512" width="512" height="512">
  <defs>
    <linearGradient id="bgGrad" x1="0%" y1="0%" x2="100%" y2="100%">
      <stop offset="0%" stop-color="{TEAL_PRIMARY}"/>
      <stop offset="100%" stop-color="{TEAL_DARK}"/>
    </linearGradient>
    <linearGradient id="copperGrad" x1="0%" y1="0%" x2="100%" y2="100%">
      <stop offset="0%" stop-color="{AMBER_GOLD}"/>
      <stop offset="100%" stop-color="{AMBER_COPPER}"/>
    </linearGradient>
  </defs>
  <rect x="16" y="16" width="480" height="480" rx="108" fill="url(#bgGrad)"/>
  <rect x="28" y="28" width="456" height="456" rx="96" fill="none" stroke="url(#copperGrad)" stroke-width="8" stroke-opacity="0.75"/>
  <!-- Stylized 'O' + 'X' geometric POS mark -->
  <circle cx="232" cy="256" r="112" fill="none" stroke="{CREAM_TEXT}" stroke-width="34"/>
  <path d="M292 156 L402 356" stroke="url(#copperGrad)" stroke-width="36" stroke-linecap="round"/>
  <path d="M402 156 L292 356" stroke="url(#copperGrad)" stroke-width="36" stroke-linecap="round"/>
  <circle cx="232" cy="256" r="34" fill="url(#copperGrad)"/>
</svg>
"""

OWNER_SVG = f"""<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 512 512" width="512" height="512">
  <defs>
    <linearGradient id="ownerBg" x1="0%" y1="0%" x2="100%" y2="100%">
      <stop offset="0%" stop-color="#090D16"/>
      <stop offset="100%" stop-color="{TEAL_DARK}"/>
    </linearGradient>
    <linearGradient id="copperGrad" x1="0%" y1="0%" x2="100%" y2="100%">
      <stop offset="0%" stop-color="{AMBER_GOLD}"/>
      <stop offset="100%" stop-color="{AMBER_COPPER}"/>
    </linearGradient>
  </defs>
  <rect x="16" y="16" width="480" height="480" rx="108" fill="url(#ownerBg)"/>
  <rect x="28" y="28" width="456" height="456" rx="96" fill="none" stroke="{TEAL_LIGHT}" stroke-width="8" stroke-opacity="0.65"/>
  <!-- Crown / Pulse Shield + OX mark -->
  <path d="M136 168 L188 112 L256 164 L324 112 L376 168 L352 204 L160 204 Z" fill="url(#copperGrad)"/>
  <circle cx="220" cy="310" r="76" fill="none" stroke="{CREAM_TEXT}" stroke-width="26"/>
  <path d="M276 238 L368 382 M368 238 L276 382" stroke="url(#copperGrad)" stroke-width="28" stroke-linecap="round"/>
</svg>
"""

CUSTOMER_SVG = f"""<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 512 512" width="512" height="512">
  <defs>
    <linearGradient id="custBg" x1="0%" y1="0%" x2="100%" y2="100%">
      <stop offset="0%" stop-color="{AMBER_COPPER}"/>
      <stop offset="100%" stop-color="{TEAL_PRIMARY}"/>
    </linearGradient>
  </defs>
  <rect x="16" y="16" width="480" height="480" rx="108" fill="url(#custBg)"/>
  <rect x="28" y="28" width="456" height="456" rx="96" fill="none" stroke="{CREAM_TEXT}" stroke-width="8" stroke-opacity="0.5"/>
  <!-- Cup & Loyalty Star Mark -->
  <path d="M144 210 H336 V306 C336 359 293 398 240 398 C187 398 144 359 144 306 Z" fill="{CREAM_TEXT}"/>
  <path d="M336 228 H366 C390 228 408 246 408 270 C408 294 390 312 366 312 H336" fill="none" stroke="{CREAM_TEXT}" stroke-width="24" stroke-linecap="round"/>
  <path d="M240 112 L255 152 L298 152 L263 176 L276 216 L240 192 L204 216 L217 176 L182 152 L225 152 Z" fill="{AMBER_GOLD}"/>
</svg>
"""

WORDMARK_SVG = f"""<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 640 160" width="640" height="160">
  <defs>
    <linearGradient id="bgGrad" x1="0%" y1="0%" x2="100%" y2="100%">
      <stop offset="0%" stop-color="{TEAL_PRIMARY}"/>
      <stop offset="100%" stop-color="{TEAL_DARK}"/>
    </linearGradient>
    <linearGradient id="copperGrad" x1="0%" y1="0%" x2="100%" y2="100%">
      <stop offset="0%" stop-color="{AMBER_GOLD}"/>
      <stop offset="100%" stop-color="{AMBER_COPPER}"/>
    </linearGradient>
  </defs>
  <rect x="12" y="16" width="128" height="128" rx="30" fill="url(#bgGrad)"/>
  <circle cx="64" cy="80" r="30" fill="none" stroke="{CREAM_TEXT}" stroke-width="10"/>
  <path d="M84 54 L116 106 M116 54 L84 106" stroke="url(#copperGrad)" stroke-width="11" stroke-linecap="round"/>
  <text x="166" y="102" font-family="Inter, Cairo, sans-serif" font-weight="800" font-size="68" fill="{TEAL_DARK}">Orderi<tspan fill="{AMBER_COPPER}">X</tspan></text>
</svg>
"""


def render_svg(svg_path: Path, png_path: Path, size: int) -> None:
    png_path.parent.mkdir(parents=True, exist_ok=True)
    subprocess.run(
        ["rsvg-convert", "-w", str(size), "-h", str(size), str(svg_path), "-o", str(png_path)],
        check=True,
    )


def make_splash(logo_png: Path, out_png: Path, bg_hex: str, w: int = 1080, h: int = 1920) -> None:
    out_png.parent.mkdir(parents=True, exist_ok=True)
    canvas = Image.new("RGBA", (w, h), bg_hex)
    logo = Image.open(logo_png).convert("RGBA")
    target = int(min(w, h) * 0.34)
    logo = logo.resize((target, target), Image.Resampling.LANCZOS)
    canvas.alpha_composite(logo, ((w - target) // 2, (h - target) // 2))
    canvas.convert("RGB").save(out_png, "PNG")


def make_ico(src_pngs: list[Path], out_ico: Path) -> None:
    out_ico.parent.mkdir(parents=True, exist_ok=True)
    subprocess.run(["magick", *[str(p) for p in src_pngs], str(out_ico)], check=True)


def make_android_res(svg_path: Path, res_dir: Path, bg_hex: str) -> None:
    densities = {
        "mipmap-mdpi": 48,
        "mipmap-hdpi": 72,
        "mipmap-xhdpi": 96,
        "mipmap-xxhdpi": 144,
        "mipmap-xxxhdpi": 192,
    }
    fg_densities = {
        "mipmap-mdpi": 108,
        "mipmap-hdpi": 162,
        "mipmap-xhdpi": 216,
        "mipmap-xxhdpi": 324,
        "mipmap-xxxhdpi": 432,
    }
    for folder, sz in densities.items():
        render_svg(svg_path, res_dir / folder / "ic_launcher.png", sz)
        render_svg(svg_path, res_dir / folder / "ic_launcher_round.png", sz)
    for folder, sz in fg_densities.items():
        fg_tmp = res_dir / folder / "_fg_tmp.png"
        render_svg(svg_path, fg_tmp, int(sz * 0.66))
        canvas = Image.new("RGBA", (sz, sz), (0, 0, 0, 0))
        fg = Image.open(fg_tmp).convert("RGBA")
        offset = (sz - fg.width) // 2
        canvas.alpha_composite(fg, (offset, offset))
        canvas.save(res_dir / folder / "ic_launcher_foreground.png", "PNG")
        fg_tmp.unlink()

    render_svg(svg_path, res_dir / "drawable" / "icon.png", 512)
    make_splash(res_dir / "drawable" / "icon.png", res_dir / "drawable" / "splash.png", bg_hex)

    anydpi = res_dir / "mipmap-anydpi-v26"
    anydpi.mkdir(parents=True, exist_ok=True)
    adaptive_xml = """<?xml version="1.0" encoding="utf-8"?>
<adaptive-icon xmlns:android="http://schemas.android.com/apk/res/android">
    <background android:drawable="@color/ic_launcher_background"/>
    <foreground android:drawable="@mipmap/ic_launcher_foreground"/>
</adaptive-icon>
"""
    (anydpi / "ic_launcher.xml").write_text(adaptive_xml)
    (anydpi / "ic_launcher_round.xml").write_text(adaptive_xml)

    values = res_dir / "values"
    values.mkdir(parents=True, exist_ok=True)
    (values / "colors.xml").write_text(
        f"""<?xml version="1.0" encoding="utf-8"?>
<resources>
    <color name="ic_launcher_background">{bg_hex}</color>
    <color name="orderix_teal">{TEAL_PRIMARY}</color>
    <color name="orderix_amber">{AMBER_COPPER}</color>
</resources>
"""
    )


def main() -> None:
    assets_dir = ROOT / "assets"
    logo_dir = ROOT / "logo"
    assets_dir.mkdir(parents=True, exist_ok=True)
    logo_dir.mkdir(parents=True, exist_ok=True)

    pos_svg = assets_dir / "orderix-mark.svg"
    pos_svg.write_text(POS_SVG)
    (logo_dir / "OrderiX.svg").write_text(POS_SVG)
    (assets_dir / "orderix-logo.svg").write_text(WORDMARK_SVG)

    owner_svg = assets_dir / "orderix-owner-mark.svg"
    owner_svg.write_text(OWNER_SVG)
    customer_svg = assets_dir / "orderix-customer-mark.svg"
    customer_svg.write_text(CUSTOMER_SVG)

    sizes = [16, 32, 44, 64, 71, 128, 150, 192, 256, 300, 512]
    for sz in sizes:
        render_svg(pos_svg, assets_dir / f"icon-{sz}.png", sz)
    render_svg(pos_svg, assets_dir / "icon.png", 512)
    make_ico(
        [assets_dir / f"icon-{s}.png" for s in (16, 32, 64, 128, 256)],
        assets_dir / "icon.ico",
    )
    make_splash(assets_dir / "icon-512.png", assets_dir / "splash.png", TEAL_DARK, 1280, 720)

    # Tauri icons
    for tauri_icons in [
        ROOT / "src-tauri" / "icons",
        ROOT / "owner-system" / "src-tauri" / "icons",
    ]:
        src_svg = owner_svg if "owner-system" in str(tauri_icons) else pos_svg
        render_svg(src_svg, tauri_icons / "32x32.png", 32)
        render_svg(src_svg, tauri_icons / "128x128.png", 128)
        render_svg(src_svg, tauri_icons / "128x128@2x.png", 256)
        render_svg(src_svg, tauri_icons / "icon.png", 512)
        make_ico(
            [tauri_icons / "32x32.png", tauri_icons / "128x128.png", tauri_icons / "128x128@2x.png"],
            tauri_icons / "icon.ico",
        )

    # Frontend icons
    fe_icons = ROOT / "frontend" / "public" / "icons"
    render_svg(pos_svg, fe_icons / "icon-192.png", 192)
    render_svg(pos_svg, fe_icons / "icon-512.png", 512)
    render_svg(customer_svg, fe_icons / "customer-192.png", 192)
    render_svg(customer_svg, fe_icons / "customer-512.png", 512)
    make_ico(
        [assets_dir / "icon-16.png", assets_dir / "icon-32.png", assets_dir / "icon-64.png"],
        ROOT / "frontend" / "src" / "app" / "favicon.ico",
    )
    make_ico(
        [assets_dir / "icon-16.png", assets_dir / "icon-32.png", assets_dir / "icon-64.png"],
        ROOT / "frontend" / "public" / "favicon.ico",
    )

    # Android adaptive icons & splash screens
    make_android_res(owner_svg, ROOT / "mobile" / "owner-android" / "res", "#090D16")
    make_android_res(customer_svg, ROOT / "mobile" / "customer-android" / "res", TEAL_DARK)

    print("OrderiX Brand Asset Pack generated successfully.")


if __name__ == "__main__":
    main()
