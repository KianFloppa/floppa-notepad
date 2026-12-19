#!/usr/bin/env python3
"""Builds the Floppad website (https://floppanotepad.pages.dev) into site/.

Version: 1.0.0 (2026-12-18)

Same design system as floppaboost.pages.dev and floppacrosshair.pages.dev (fonts, header, footer, security headers,
sitemap rules), with a terracotta accent taken from the app icon. Facts on the site come from the project itself:
  - version, date, SHA-256 and sizes from site/version.json and the files next to it
  - the patch notes from site/changelog.json (written by release.sh)
It also writes sitemap.xml (lastmod = the day a page really changed, kept in tools/site_lastmod.json), robots.txt,
llms.txt, security.txt, 404.html, the icons and the share picture assets/og.png. The only script is the shared footer.

Never moves /FloppaNotepad.exe, /floppa-notepad-linux-x86_64 or /version.json (the app's updater relies on them).
Usage: python3 tools/build_site.py   (release.sh runs it)
"""
import datetime
import hashlib
import html
import io
import json
import pathlib
import zoneinfo

ROOT = pathlib.Path(__file__).resolve().parent.parent
OUT = ROOT / "site"
SRC = ROOT / "tools" / "site"
HOST = "https://floppanotepad.pages.dev"
PATREON = "https://www.patreon.com/c/kianfloppa"
IMPRINT = "https://mein.online-impressum.de/kianfloppa/"
CONTACT = "https://floppaland.com/contact/"
DISCORD = "https://discord.gg/eMkAEEGpPB"
GITHUB = "https://github.com/KianFloppa/floppa-notepad"
BING = "9A0A752A0233CA00ADC194C65C154B3F"  # same Bing Webmaster code on every KianFloppa site
INDEXNOW_KEY = "7d3c1f0a9b8e4c26a5f1e2d3c4b5a697"
GOOGLE_FILE = "googlee3e2342532254b80.html"  # same Google Search Console verification file as the other KianFloppa sites
EXE = "FloppaNotepad.exe"
LIN = "floppa-notepad-linux-x86_64"
TODAY = datetime.datetime.now(zoneinfo.ZoneInfo("Europe/Berlin")).date()
MONTHS = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"]

e = html.escape


def nice_date(iso):
    y, m, d = (int(x) for x in iso.split("-"))
    return f"{d} {MONTHS[m - 1]} {y}"


VERSION = json.loads((OUT / "version.json").read_text(encoding="utf-8"))
LOG = json.loads((OUT / "changelog.json").read_text(encoding="utf-8"))
VER = VERSION["version"]
UPDATED = nice_date(VERSION.get("date") or LOG[0]["date"])


def mb(name):
    return f"{(OUT / name).stat().st_size / 1_000_000:.1f} MB"


SIZE = mb(EXE)
LSIZE = mb(LIN)


# copy the shared assets first: page templates below hash them for cache busting
(OUT / "assets").mkdir(parents=True, exist_ok=True)
for _f in ("site.css", "kf-footer.css", "kf-footer.js"):
    (OUT / "assets" / _f).write_text((SRC / _f).read_text(encoding="utf-8"), encoding="utf-8")


def asset_v(name):
    return hashlib.sha256((OUT / "assets" / name).read_bytes()).hexdigest()[:10]


# ---------------------------------------------------------------- page frame

NAV = [("/features/", "Features"), ("/replace-windows-notepad/", "Replace Windows Notepad"), ("/patch-notes/", "Patch notes")]


def header(path):
    links = "".join(f'<a href="{h}"{" aria-current=\"page\"" if path == h else ""}>{t}</a>' for h, t in NAV)
    dl_cur = ' aria-current="page"' if path == "/download/" else ""
    return f"""<header class="top"><div class="wrap">
<a class="brand" href="/"><img src="/icon.png" alt="" width="32" height="32"><span>FLOPPAD</span></a>
<nav aria-label="Main">{links}</nav>
<a class="top-dl" href="/download/"{dl_cur}>Download</a>
</div></header>"""


FOOTER = f"""<footer class="foot"><div class="wrap">
<div id="kf-footer" data-by="Made by" data-links="Legal imprint|{IMPRINT};Privacy|/privacy/;Terms|/legal/;Source code|{GITHUB}" data-note="Only official download: floppanotepad.pages.dev. Not affiliated with Microsoft. Windows is a trademark of Microsoft Corporation."></div>
</div></footer>
<script src="/assets/kf-footer.js?v={asset_v('kf-footer.js')}" defer></script>"""


def breadcrumbs(path, name):
    return {"@context": "https://schema.org", "@type": "BreadcrumbList", "itemListElement": [
        {"@type": "ListItem", "position": 1, "name": "Floppad", "item": HOST + "/"},
        {"@type": "ListItem", "position": 2, "name": name, "item": HOST + path}]}


PAGES = {}


def page(path, title, desc, main, crumb=None, ld=None, noindex=False, extra_head=""):
    assert len(title) <= 70, title
    assert 50 <= len(desc) <= 160, (path, len(desc))
    canonical = HOST + path
    lds = list(ld or [])
    if crumb:
        lds.append(breadcrumbs(path, crumb))
    ld_html = "".join(f'<script type="application/ld+json">{json.dumps(x, ensure_ascii=False)}</script>\n' for x in lds)
    robots = '<meta name="robots" content="noindex">\n' if noindex else ""
    PAGES[path] = f"""<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{e(title)}</title>
<meta name="description" content="{e(desc)}">
{robots}<link rel="canonical" href="{canonical}">
<meta property="og:type" content="website">
<meta property="og:site_name" content="Floppad">
<meta property="og:title" content="{e(title)}">
<meta property="og:description" content="{e(desc)}">
<meta property="og:url" content="{canonical}">
<meta property="og:image" content="{HOST}/assets/og.png">
<meta property="og:image:width" content="1200">
<meta property="og:image:height" content="630">
<meta property="og:image:alt" content="Floppad: a fast notepad without AI or bloat">
<meta name="twitter:card" content="summary_large_image">
<meta name="theme-color" content="#1a1d21">
<link rel="icon" type="image/png" href="/favicon.png">
<link rel="preload" href="/fonts/chakra-petch-latin-700-normal.woff2" as="font" type="font/woff2" crossorigin>
<link rel="preload" href="/fonts/atkinson-hyperlegible-latin-400-normal.woff2" as="font" type="font/woff2" crossorigin>
<link rel="stylesheet" href="/assets/site.css?v={asset_v('site.css')}">
<link rel="stylesheet" href="/assets/kf-footer.css?v={asset_v('kf-footer.css')}">
{extra_head}{ld_html}</head>
<body>
<a class="skip" href="#main">Skip to content</a>
{header(path)}
<main id="main">
{main}
</main>
{FOOTER}
</body>
</html>
"""


# ---------------------------------------------------------------- pages

AUTHOR = {"@type": "Person", "name": "KianFloppa", "url": "https://kianfloppa.pages.dev/"}
SHORT = "Floppad (Floppa Notepad): free, fast notepad for Windows and Linux in Rust. Tabs, spell check, Markdown, printing. No AI, no account, no bloat."
APP_LD = {
    "@context": "https://schema.org", "@type": "SoftwareApplication", "name": "Floppad", "alternateName": ["Floppa Notepad", "FloppaNotepad"],
    "description": SHORT, "applicationCategory": "UtilitiesApplication", "applicationSubCategory": "Text editor",
    "operatingSystem": "Windows 10, Windows 11, Linux",
    "softwareVersion": VER, "datePublished": "2026-12-18", "dateModified": VERSION.get("date", ""),
    "downloadUrl": HOST + "/download/", "fileSize": SIZE, "isAccessibleForFree": True,
    "license": "https://opensource.org/license/mit", "sameAs": [GITHUB],
    "offers": {"@type": "Offer", "price": "0", "priceCurrency": "EUR"}, "author": AUTHOR,
    "url": HOST + "/", "image": HOST + "/assets/og.png",
}
SITE_LD = {"@context": "https://schema.org", "@type": "WebSite", "name": "Floppad", "alternateName": "Floppa Notepad", "url": HOST + "/", "author": AUTHOR}
GH_SVG = '<svg viewBox="0 0 16 16" aria-hidden="true"><path d="M8 0C3.58 0 0 3.58 0 8c0 3.54 2.29 6.53 5.47 7.59.4.07.55-.17.55-.38 0-.19-.01-.82-.01-1.49-2.01.37-2.53-.49-2.69-.94-.09-.23-.48-.94-.82-1.13-.28-.15-.68-.52-.01-.53.63-.01 1.08.58 1.23.82.72 1.21 1.87.87 2.33.66.07-.52.28-.87.51-1.07-1.78-.2-3.64-.89-3.64-3.95 0-.87.31-1.59.82-2.15-.08-.2-.36-1.02.08-2.12 0 0 .67-.21 2.2.82.64-.18 1.32-.27 2-.27.68 0 1.36.09 2 .27 1.53-1.04 2.2-.82 2.2-.82.44 1.1.16 1.92.08 2.12.51.56.82 1.27.82 2.15 0 3.07-1.87 3.75-3.65 3.95.29.25.54.73.54 1.48 0 1.07-.01 1.93-.01 2.2 0 .21.15.46.55.38A8.013 8.013 0 0016 8c0-4.42-3.58-8-8-8z"/></svg>'


def preview():
    lines = [
        ("Shopping list", False), ("", False), ("- coffee beans", False), ("- oat milk", False),
        ('- <mark class="act">cat</mark> food (the good one)', True), ("- batteries for the controller", False),
        ("", False), ('Notes: the <mark>cat</mark> knocked the plant over again<span class="np-caret"></span>', False),
    ]
    ln = "".join(f"<span>{i + 1}</span>" for i in range(len(lines)))
    code = "".join((f'<span class="cur">{t}</span>' if cur else t + "\n") for t, cur in lines)
    return f"""<div class="np" aria-label="Preview of Floppad">
<div class="np-tabs"><span class="np-tab on">shopping.txt <span class="np-dot"></span></span><span class="np-tab">todo.md</span><span class="np-tab">server.log</span></div>
<div class="np-menu"><span>File</span><span>Edit</span><span>View</span></div>
<div class="np-find"><b>cat</b><i>Previous</i><i>Next</i><i>Aa</i><i>Whole word</i><span>1 of 2</span></div>
<div class="np-body"><div class="np-ln">{ln}</div><div class="np-code">{code}</div></div>
<div class="np-status"><span>Ln 5, Col 6</span><span>3 selected</span><span>Windows (CRLF) &nbsp; UTF-8</span></div>
</div>"""


def home():
    main = f"""<div class="wrap hero">
<div class="hero-text">
<h1>Notepad, minus the&nbsp;bloat.</h1>
<p class="lede">Floppad (also called Floppa Notepad) is a free, lightweight notepad for Windows and Linux, written in Rust. It opens instantly, handles files with millions of lines, and has tabs, find and replace and everything else you use Notepad for. No AI, no account, no ads. It can even take over from the Windows Notepad.</p>
<div class="hero-cta"><a class="btn-dl" href="/download/">Download for free</a> <a class="btn-src" href="{GITHUB}" rel="noopener">{GH_SVG}Source code</a></div>
<div class="open"><span>Open source, MIT license</span><span>No AI, no account</span><span>Windows and Linux</span></div>
<p class="meta">Version {VER}, updated {UPDATED}. One file, {SIZE} for Windows, no installer needed.</p>
</div>
{preview()}
</div>
<div class="wrap"><div class="facts">
<a class="fact" href="/features/#fast"><b>Opens instantly</b><span>A small native app. Only the lines on your screen are ever drawn, so a 150 MB log scrolls as smoothly as a short note.</span></a>
<a class="fact" href="/features/#noai"><b>No AI, no account</b><span>No writing assistant, no sign-in, no ads, no tracking. Just your text.</span></a>
<a class="fact" href="/features/#tabs"><b>Tabs that remember</b><span>Close the window and your tabs come back next time, unsaved text included.</span></a>
<a class="fact" href="/features/#find"><b>Find and replace</b><span>Match case, whole word and regular expressions, with every match highlighted.</span></a>
<a class="fact" href="/replace-windows-notepad/"><b>Takes over from Notepad</b><span>Make it the default for text files, or let it open whenever anything starts notepad.exe. One click to undo.</span></a>
<a class="fact" href="/features/#files"><b>Every Notepad file</b><span>UTF-8, UTF-16 and ANSI, Windows, Unix and Mac line endings, and files changed by other programs.</span></a>
</div></div>
<div class="wrap narrow prose">
<h2>Floppad and the Windows 11 Notepad</h2>
<p>The Windows 11 Notepad got tabs, but also AI writing tools, formatting and a sign-in for some of it. Floppad keeps what's useful and leaves the rest out.</p>
{compare_table()}
<p class="small">The Windows Notepad's AI tools can be switched off in its settings, and its app can be removed. Floppad can do that for you: see <a href="/replace-windows-notepad/">Replace Windows Notepad</a>.</p>
</div>
<div class="wrap"><div class="more"><h2>More free tools</h2><div class="more-list"><a href="https://floppamedia.pages.dev/"><img src="/assets/more-floppa-media.png" alt="" width="40" height="40" loading="lazy"><span><b>Floppa Media</b>Pictures, videos and music in one fast player. Replaces Photos and Media Player.</span></a><a href="https://floppashot.pages.dev/"><img src="/assets/more-floppa-shot.png" alt="" width="40" height="40" loading="lazy"><span><b>Floppa Shot</b>Print Screen, mark it up, copy the text. Replaces the Snipping Tool.</span></a></div></div></div>
<div class="wrap"><div class="support">
<p><b>Free, no ads, no account.</b> Made by KianFloppa. Support on Patreon means more time for Floppad and my other game projects and content.</p>
<a class="btn-line" href="{PATREON}" rel="noopener">Support on Patreon</a>
</div></div>"""
    page("/", "Floppad (Floppa Notepad): free, fast notepad without AI", SHORT, main, ld=[SITE_LD, APP_LD],
         extra_head=f'<meta name="msvalidate.01" content="{BING}">\n')


def compare_table():
    rows = [
        ("Tabs", "Yes", "Yes"),
        ("Keeps unsaved tabs after closing", "Yes", "Yes"),
        ("AI writing tools (rewrite, summarize)", "No, never", "Yes, can be switched off"),
        ("Needs an account for some features", "No", "For the AI tools"),
        ("Markdown formatting and links", "Yes, can be switched off", "Yes"),
        ("Spell check", "Yes, off until you want it", "Yes"),
        ("Printing", "Yes", "Yes"),
        ("Search through all open tabs", "Yes", "No"),
        ("Find and replace with regular expressions", "Yes", "No: match case and wrap around"),
        ("Runs on Linux", "Yes", "No"),
        ("Open source", "Yes (MIT)", "No"),
    ]
    body = "".join(f'<tr><td>{e(a)}</td><td class="yes">{e(b)}</td><td class="no">{e(c)}</td></tr>' for a, b, c in rows)
    return f'<table class="cmp"><thead><tr><th></th><th>Floppad</th><th>Windows 11 Notepad</th></tr></thead><tbody>{body}</tbody></table>'


SMARTSCREEN = f"""<div class="warn">
<h2>Windows will probably warn you once</h2>
<p>Floppad is new and isn't code-signed yet, because a signing certificate costs money every year. So your browser and Windows SmartScreen may say they don't know it. It's a false alarm, and all of the code is <a href="{GITHUB}" rel="noopener">public on GitHub</a>.</p>
<ol class="steps">
<li>Your browser says the file isn't commonly downloaded: choose <b>Keep</b>.</li>
<li>Windows says <b>Windows protected your PC</b>: click <b>More info</b>, then <b>Run anyway</b>.</li>
</ol>
</div>"""


def download():
    main = f"""<div class="wrap narrow">
<h1>Download Floppad</h1>
<p class="lede">Free, version {VER}, updated {UPDATED}. It updates itself when a new version comes out (you can switch that off).</p>
<div class="os">
<div class="dl-card"><h2>Windows</h2>
<a class="btn-dl" href="/{EXE}" download>Download for Windows</a>
<p class="meta">{EXE}, {SIZE}. Windows 10 and 11, 64-bit. Runs as it is; <b>Install</b> in its settings adds it to the Start menu.</p></div>
<div class="dl-card"><h2>Linux</h2>
<a class="btn-dl" href="/{LIN}" download>Download for Linux</a>
<p class="meta">{LIN}, {LSIZE}. 64-bit, X11 and Wayland, glibc 2.31 or newer (Ubuntu 20.04, Debian 11, Fedora 32 and later).</p></div>
</div>
{SMARTSCREEN}
<h2 class="sub">Get started on Windows</h2>
<ol class="steps">
<li>Start {EXE}. It works right away, from any folder.</li>
<li>Open <b>Settings</b> (the gear at the top right) and click <b>Install</b> under <b>Make it your notepad</b>. That puts it in your Start menu and in "Open with".</li>
<li>Want it to open your text files? The same page has the buttons for that. See <a href="/replace-windows-notepad/">Replace Windows Notepad</a>.</li>
</ol>
<h2 class="sub">Get started on Linux</h2>
<ol class="steps">
<li>Make the file runnable: <code>chmod +x {LIN}</code>, then start it: <code>./{LIN}</code>.</li>
<li>In <b>Settings</b>, <b>Install</b> copies it to <code>~/.local/bin</code> and adds it to your app menu. <b>Make default</b> opens text files with it.</li>
</ol>
<h2 class="sub">Stuck? Pick what you see</h2>
<details><summary>Your browser blocked the download</summary>
<p><b>Chrome</b>: press Ctrl+J to open your downloads, open the menu next to {EXE}, choose <b>Keep</b> (it may say <b>Download suspicious file</b>) and confirm.</p>
<p><b>Edge</b>: open the downloads (Ctrl+J), open the menu next to the file, choose <b>Keep</b>, then <b>Show more</b> and <b>Keep anyway</b>.</p>
<p><b>Firefox</b>: open the downloads list at the top right, right-click the file and choose <b>Allow Download</b>.</p>
<p>Only keep the file if you downloaded it from floppanotepad.pages.dev.</p>
</details>
<details><summary>Windows blocked it</summary>
<p><b>Windows protected your PC</b> (SmartScreen): click <b>More info</b>, then <b>Run anyway</b>. It shows because the app is new and not signed yet.</p>
<p><b>Smart App Control</b> blocked it: the app can't start while Smart App Control is on. Please don't switch Smart App Control off just for this: Windows can't switch it back on later without a reset.</p>
</details>
<details><summary>Your antivirus removed it</summary>
<p><b>Microsoft Defender</b>: open Windows Security, go to <b>Virus &amp; threat protection</b>, then <b>Protection history</b>, open the entry for {EXE} and choose <b>Restore</b> or <b>Allow on device</b>. Other antivirus programs have a quarantine list with a restore button.</p>
</details>
<details><summary>On Linux it doesn't start</summary>
<p>Start it from a terminal to see the message. It needs a desktop with OpenGL (any normal desktop has it). File dialogs use your desktop's own dialog through xdg-desktop-portal, which almost every desktop has installed.</p>
</details>
<details id="check"><summary>Check that you got the real file</summary>
<p>Windows: open a command window in your Downloads folder and run <code>certutil -hashfile {EXE} SHA256</code>. Linux: <code>sha256sum {LIN}</code>. The result must be exactly this (version {VER}):</p>
<p>Windows: <code class="hash">{VERSION["windows"]["sha256"]}</code></p>
<p>Linux: <code class="hash">{VERSION["linux"]["sha256"]}</code></p>
</details>
<p class="small">Everything the app can do is on the <a href="/features/">features page</a>. Every version is in the <a href="/patch-notes/">patch notes</a>.</p>
<p class="small">Floppad is free. If it helps you, you can <a href="{PATREON}" rel="noopener">support it on Patreon</a>.</p>
</div>"""
    page("/download/", "Download – Floppad",
         f"Download Floppad {VER} for Windows or Linux for free, and what to click when your browser or SmartScreen warns you about the new app.",
         main, crumb="Download")


def features():
    main = """<div class="wrap narrow prose">
<h1>Features</h1>
<p class="lede">Everything you use Notepad for, a few things you wished it had, and nothing that gets in the way.</p>
<h2 id="fast">Fast, also with huge files</h2>
<p>Floppad is a small native app written in Rust. Text is kept in a rope (a tree of small pieces), so typing in the middle of a giant file is as quick as in a tiny one, and only the lines on screen are ever laid out and drawn. Files over 4 MB open in the background while the window stays usable. When nothing changes, the app does nothing at all: no animations, no background work.</p>
<h2 id="noai">No AI, no account, no bloat</h2>
<p>No writing assistant, no sign-in, no ads, no tracking, and plain text stays plain text. The only time it goes online is a small daily update check, which you can switch off.</p>
<h2 id="tabs">Tabs and sessions</h2>
<ul class="ticks">
<li><b>Tabs</b><span>Ctrl+N for a new tab, Ctrl+W to close, Ctrl+Tab to switch, middle-click a tab to close it.</span></li>
<li><b>Nothing gets lost</b><span>Close the window and your tabs come back next time, unsaved text included. You can turn that off, then it asks about unsaved changes like the classic Notepad.</span></li>
<li><b>One window</b><span>Opening another file while the app runs adds a tab to the open window. Ctrl+Shift+N opens a second window.</span></li>
<li><b>Drag and drop</b><span>Drop files on the window to open them.</span></li>
</ul>
<h2 id="find">Find and replace</h2>
<p>Ctrl+F finds, Ctrl+H replaces, F3 and Shift+F3 jump between matches. Every match is highlighted, with a count. Match case, whole word and regular expressions (with $1, $2 groups in the replacement). Replace all is one undo step. Turn on <b>All tabs</b> and Next and Previous go through every open tab. Save all is Ctrl+Alt+S.</p>
<h2 id="markdown">Markdown</h2>
<p>Markdown files (.md) open formatted: headings, bold and italic text, lists, checkboxes, quotes, code, tables and clickable links. Switch between <b>Formatted</b> and <b>Plain text</b> in the status bar or with Ctrl+Shift+M; double-click a paragraph to edit it right there.</p>
<h2 id="spelling">Spell check</h2>
<p>Off until you switch it on (View menu). Words that look misspelled get a red wavy line; right-click for suggestions, Add to dictionary or Ignore. It skips file names, web addresses, code-like words and acronyms. No dictionaries are bundled: on Windows it uses the spell checker built into Windows with the languages you have, on Linux the Hunspell dictionaries already on your system.</p>
<h2 id="print">Printing</h2>
<p>Ctrl+P opens the normal Windows print dialog, so every printer and Microsoft Print to PDF works. Pages get the file name at the top and the page number at the bottom, like Notepad, and long lines wrap. Print just the selection or a range of pages. On Linux it prints through CUPS.</p>
<h2>Editing</h2>
<ul class="ticks">
<li><b>Undo and redo</b><span>Per word, not per letter, as far back as you need. Undoing back to the saved text marks the tab as saved again.</span></li>
<li><b>Line tools</b><span>Duplicate line (Ctrl+D), move lines (Alt+Up and Down), indent or unindent a selection with Tab and Shift+Tab, sort lines, remove duplicate or empty lines, trim trailing spaces, UPPER, lower and Title case.</span></li>
<li><b>Go to line</b><span>Ctrl+G, like the classic Notepad. F5 inserts the time and date.</span></li>
<li><b>Smart Home key</b><span>The first press jumps to the first letter of the line, the second to its very start.</span></li>
</ul>
<h2 id="files">Every file Notepad opens</h2>
<p>UTF-8 with and without BOM, UTF-16 LE and BE, and ANSI (Windows-1252), detected automatically. Windows (CRLF), Unix (LF) and old Mac (CR) line endings are kept as they are; change either one in the status bar. If saving as ANSI would lose characters, it asks first. Saving writes a temporary file and swaps it in, so a crash can't leave a half-written file. When another program changes an open file, unchanged tabs reload by themselves and changed ones ask.</p>
<h2>Looks</h2>
<ul class="ticks">
<li><b>Light and dark</b><span>Follows your system, or pick one.</span></li>
<li><b>Your font</b><span>Consolas (the Notepad font), Cascadia Mono, Lucida Console or Courier New on Windows, any common monospace font on Linux. Zoom with Ctrl+Plus, Ctrl+Minus or Ctrl+mouse wheel.</span></li>
<li><b>Optional extras</b><span>Line numbers, word wrap (Alt+Z), visible spaces and tabs, current line highlight, status bar with line, column, characters and words.</span></li>
<li><b>Every language</b><span>Fonts for Chinese, Japanese, Korean, Thai, Hindi and more are loaded from your system only when a file needs them, so they cost no memory otherwise.</span></li>
</ul>
<h2>Good to know</h2>
<ul class="ticks">
<li><b>Settings</b><span>Saved in <code>%APPDATA%\\FloppaNotepad</code> on Windows and <code>~/.config/floppa-notepad</code> on Linux.</span></li>
<li><b>Right-click menu</b><span>Undo, cut, copy, paste, delete and select all, plus spelling suggestions when spell check is on.</span></li>
</ul>
</div>"""
    page("/features/", "Features – Floppad",
         "Tabs that keep unsaved text, find in all tabs, spell check, Markdown view, printing, huge files, every Notepad encoding. No AI, no account.",
         main, crumb="Features")


def replace_page():
    main = f"""<div class="wrap narrow prose">
<h1>Replace Windows Notepad</h1>
<p class="lede">Floppad can take over every job of the Windows Notepad, in four small steps you can each undo. You find all of them in the app under <b>Settings &gt; Make it your notepad</b>.</p>
<h2>1. Install</h2>
<p>Copies the app to <code>%LOCALAPPDATA%\\Programs\\Floppa Notepad</code>, adds it to the Start menu, to "Open with" and to "Edit with Floppad" in the right-click menu, and to <b>Installed apps</b> in Windows Settings so it can be uninstalled like any other app. No admin rights needed.</p>
<h2>2. Make it the default for text files</h2>
<p>Windows doesn't let apps make themselves the default. The button opens the right page of Windows Settings; pick Floppad for <code>.txt</code> and any other type you like (.log, .ini, .json, .md and more are offered).</p>
<h2>3. Replace notepad.exe</h2>
<p>Lots of things start <code>notepad.exe</code> directly: the Run box, scripts, installers and other programs. This step makes all of them open Floppad. It uses the same standard Windows setting (Image File Execution Options) that Notepad++ uses for this, so <b>nothing of Windows is deleted or changed on disk</b>. Windows asks for admin permission once. <b>Undo</b> on the same page, or uninstalling Floppad, gives notepad.exe back to Windows.</p>
<h2>4. Remove the Windows 11 Notepad app (optional)</h2>
<p>The Windows 11 Notepad is a normal app that can be uninstalled for your user. Removing it saves almost no disk space; the point is getting its AI writing tools and its own updates out of the way. Floppad does it with one click, and shows a <b>Reinstall it</b> button afterwards that opens the official Notepad page in the Microsoft Store, in case you ever want it back.</p>
<h2>How much does it change?</h2>
<p>Honestly: your PC won't get faster in games, because Notepad doesn't run while you play. What changes is that opening text files is instant, big files don't freeze anything, and there's no AI or account prompt in the way. The old classic notepad.exe stays on your PC (Windows protects it, and deleting it would only make Windows repair it), but with step 3 it never opens again.</p>
<h2>Undo everything</h2>
<ul class="ticks">
<li><b>Step 3</b><span>Settings &gt; Make it your notepad &gt; Undo. Or uninstall: that undoes it too.</span></li>
<li><b>Steps 1 and 2</b><span>Windows Settings &gt; Apps &gt; Installed apps &gt; Floppad &gt; Uninstall.</span></li>
<li><b>Step 4</b><span>The Reinstall button in the app, or search for Notepad in the Microsoft Store.</span></li>
</ul>
<h2>On Linux</h2>
<p><b>Install</b> copies the app to <code>~/.local/bin</code> with an app menu entry and icon. <b>Make default</b> sets it as the app for plain text files with <code>xdg-mime</code>.</p>
<p><a class="btn-dl" href="/download/">Download Floppad</a></p>
</div>"""
    page("/replace-windows-notepad/", "Replace Windows Notepad (and get rid of its AI) – Floppad",
         "Make Floppad open your text files and every notepad.exe call, and remove the Windows 11 Notepad app. Four steps, each one easy to undo.",
         main, crumb="Replace Windows Notepad")


def patch_notes():
    def item(x, first):
        vid = "v" + x["version"].replace(".", "-")
        return (f'<li id="{vid}"{" class=\"newest\"" if first else ""}><div class="ver">Version {e(x["version"])}'
                f'<small>{nice_date(x["date"]) if x.get("date") else ""}</small></div><p>{e(x["notes"])}</p></li>')
    main = f"""<div class="wrap narrow">
<h1>Patch notes</h1>
<p class="lede">Every version in plain language, newest first. The app updates itself, or get the newest version on the <a href="/download/">download page</a>; your tabs and settings stay.</p>
<ul class="notes">{"".join(item(x, i == 0) for i, x in enumerate(LOG))}</ul>
</div>"""
    page("/patch-notes/", "Patch notes – Floppad",
         f"Every Floppad version in plain language, newest first. The latest is version {VER} from {UPDATED}.",
         main, crumb="Patch notes")


def privacy():
    main = f"""<div class="wrap narrow prose">
<h1>Privacy policy</h1>
<p class="lede">No cookies, no tracking, no ads, no accounts. Your text never leaves your computer. Last updated 18 December 2026.</p>
<h2>1. Who is responsible</h2>
<p>KianFloppa, with address and email in the <a href="{IMPRINT}" rel="noopener">legal imprint</a>. You can also write through the <a href="/contact/">contact page</a>.</p>
<h2>2. Hosting</h2>
<p>This website, the downloads and the update information are hosted by Cloudflare, Inc. (San Francisco, USA) with Cloudflare Pages. To deliver a page or a file, Cloudflare processes your IP address, the date and time, the requested address and your browser or app name. Legal basis: Art. 6(1)(f) GDPR (a working, secure website and updates). Transfers to the USA rely on the EU-US Data Privacy Framework and standard contractual clauses.</p>
<h2>3. The app</h2>
<p>Floppad runs on your computer. Your files, your unsaved tabs and your settings stay there (<code>%APPDATA%\\FloppaNotepad</code> on Windows, <code>~/.config/floppa-notepad</code> on Linux). There is no telemetry and no crash reporting.</p>
<p>The only connection the app makes is the update check: at most once a day it downloads <code>{HOST}/version.json</code>, and when you click <b>Update</b>, the new version. Like any download, this goes through Cloudflare as described in section 2; nothing about you or your files is sent. You can switch the automatic check off in Settings &gt; Updates.</p>
<h2>4. Links to other sites</h2>
<p>Links to Patreon, GitHub, Discord, my other sites and the imprint provider send nothing until you click them. Then their own privacy policies apply.</p>
<h2>5. Email</h2>
<p>If you email me, I use your address and message only to answer you (Art. 6(1)(b) or (f) GDPR) and delete them when they're no longer needed.</p>
<h2>6. Your rights</h2>
<p>You have the right to access (Art. 15 GDPR), rectification (Art. 16), erasure (Art. 17), restriction (Art. 18), data portability (Art. 20) and to object (Art. 21). Write to the email address in the legal imprint. You can also complain to a data protection supervisory authority (Art. 77 GDPR).</p>
</div>"""
    page("/privacy/", "Privacy policy – Floppad",
         "Privacy policy of Floppad and its website: no cookies, no tracking, your text stays on your computer, and the update check can be switched off.",
         main, crumb="Privacy policy")


def legal():
    main = f"""<div class="wrap narrow prose">
<h1>Terms</h1>
<h2>Legal imprint</h2>
<p>The legal imprint (Impressum) of KianFloppa is at <a href="{IMPRINT}" rel="noopener">mein.online-impressum.de/kianfloppa</a>.</p>
<h2>License</h2>
<p>Floppad is free and open source under the <a href="{GITHUB}/blob/main/LICENSE" rel="noopener">MIT license</a>: you may use, copy, change and share it; the license text has to stay with it. The only official download is on this site, so please share the link instead of the file. The fonts on this site are under the SIL Open Font License (<a href="/fonts/OFL-chakra-petch.txt">Chakra Petch</a>, <a href="/fonts/OFL-atkinson-hyperlegible.txt">Atkinson Hyperlegible</a>).</p>
<h2>Use at your own risk</h2>
<p>Floppad is given away for free; liability is limited as far as the law allows, which for a free gift under German law means intent and gross negligence (&sect; 521 BGB). Nothing here limits liability where the law doesn't allow it. Keep backups of files that matter to you.</p>
<h2>Trademarks</h2>
<p>Floppad is not affiliated with, endorsed by or connected to Microsoft. Windows, Notepad and Microsoft Store are trademarks of Microsoft Corporation. Linux is a trademark of Linus Torvalds. Other names belong to their owners.</p>
<h2>Downloads</h2>
<p>The only official download is on this site. A file from anywhere else may be changed: check it with the SHA-256 value on the <a href="/download/#check">download page</a>.</p>
</div>"""
    page("/legal/", "Terms – Floppad",
         "Legal imprint, license, terms of use and trademark notes for Floppad, the free and fast notepad for Windows and Linux without AI.",
         main, crumb="Terms")


def contact():
    main = f"""<div class="wrap narrow prose">
<h1>Contact</h1>
<p class="lede">For problems, ideas, press and business.</p>
<div class="two">
<section><h2>Email</h2><p>My email address is on my <a href="{CONTACT}" rel="noopener">main contact page</a> and in the <a href="{IMPRINT}" rel="noopener">legal imprint</a>. I usually reply within a few days.</p></section>
<section><h2>Bugs and ideas</h2><p>Open an issue on <a href="{GITHUB}/issues" rel="noopener">GitHub</a>, or ask in the <a href="{DISCORD}" rel="noopener">Floppa Discord</a>.</p></section>
</div>
<h2>A good bug report has</h2>
<ul class="ticks"><li><b>The Floppad version</b><span>It's in Settings &gt; About and on the <a href="/patch-notes/">patch notes</a>.</span></li>
<li><b>Your system</b><span>Windows: press Windows+R, type winver, press Enter. Linux: your distribution and desktop.</span></li>
<li><b>What you did and what you saw</b><span>A screenshot helps most. If it's about one file, its encoding and size help too (both are in the status bar).</span></li></ul>
<p class="small">What happens with your email is in the <a href="/privacy/">privacy policy</a>.</p>
</div>"""
    page("/contact/", "Contact – Floppad",
         "Contact KianFloppa about Floppad: email for problems, press and business, GitHub issues and the Floppa Discord for bugs and ideas.",
         main, crumb="Contact")


def not_found():
    main = """<div class="wrap narrow"><h1>Page not found</h1>
<p class="lede">This address doesn't exist (any more). The site has a <a href="/download/">download page</a>, the <a href="/features/">features</a> and how to <a href="/replace-windows-notepad/">replace Windows Notepad</a>.</p></div>"""
    page("/404/", "Page not found – Floppad",
         "This page of the Floppad website doesn't exist. Go to the download page, the features or the guide to replacing Windows Notepad.",
         main, noindex=True)


# ---------------------------------------------------------------- files around the pages

def write(rel, data):
    p = OUT / rel
    p.parent.mkdir(parents=True, exist_ok=True)
    b = data.encode("utf-8") if isinstance(data, str) else data
    if not p.exists() or p.read_bytes() != b:
        p.write_bytes(b)


def icons():
    from PIL import Image
    raw = (ROOT / "assets" / "icon256.rgba").read_bytes()
    src = Image.frombytes("RGBA", (256, 256), raw)
    for name, size in (("icon.png", 128), ("favicon.png", 48)):
        buf = io.BytesIO()
        src.resize((size, size), Image.LANCZOS).save(buf, "PNG")
        write(name, buf.getvalue())


def og_image():
    from fontTools.ttLib import TTFont
    from PIL import Image, ImageDraw, ImageFont

    def font(name, size):
        f = TTFont(str(OUT / "fonts" / name))
        f.flavor = None
        b = io.BytesIO()
        f.save(b)
        b.seek(0)
        return ImageFont.truetype(b, size)
    img = Image.new("RGB", (1200, 630), "#1a1d21")
    d = ImageDraw.Draw(img)
    d.rectangle([0, 0, 1200, 8], fill="#e06c4c")
    icon = Image.open(ROOT / "assets" / "icon512.png").convert("RGBA").resize((96, 96), Image.LANCZOS)
    img.paste(icon, (80, 92), icon)
    big = font("chakra-petch-latin-700-normal.woff2", 64)
    d.text((196, 104), "FLOPPAD", font=big, fill="#eceef0")
    d.text((196 + d.textlength("FLOPPAD  ", font=big), 126), "Floppa Notepad", font=font("atkinson-hyperlegible-latin-400-normal.woff2", 32), fill="#a3abb4")
    head = font("chakra-petch-latin-700-normal.woff2", 76)
    d.text((80, 250), "Notepad, minus", font=head, fill="#eceef0")
    d.text((80, 336), "the bloat.", font=head, fill="#eceef0")
    body = font("atkinson-hyperlegible-latin-400-normal.woff2", 34)
    d.text((80, 470), "Free and fast. No AI, no account. Windows and Linux.", font=body, fill="#a3abb4")
    d.text((80, 520), "floppanotepad.pages.dev", font=font("atkinson-hyperlegible-latin-700-normal.woff2", 34), fill="#f5a524")
    big_icon = Image.open(ROOT / "assets" / "icon512.png").convert("RGBA").resize((300, 300), Image.LANCZOS)
    img.paste(big_icon, (840, 200), big_icon)
    buf = io.BytesIO()
    img.save(buf, "PNG")
    write("assets/og.png", buf.getvalue())


HEADERS = f"""# Security headers (same rules as the other KianFloppa sites: SECURITY.md in floppatreasure-site).
# The only script is the shared footer, so script-src stays 'self' only.
/*
  Strict-Transport-Security: max-age=31536000; includeSubDomains
  Content-Security-Policy: default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; font-src 'self'; connect-src 'self'; frame-src 'none'; object-src 'none'; base-uri 'self'; form-action 'self'; frame-ancestors 'self'; upgrade-insecure-requests
  X-Frame-Options: SAMEORIGIN
  X-Content-Type-Options: nosniff
  Referrer-Policy: strict-origin-when-cross-origin
  Permissions-Policy: camera=(), microphone=(), geolocation=(), payment=(), usb=(), serial=(), bluetooth=(), interest-cohort=(), browsing-topics=()
  Cross-Origin-Opener-Policy: same-origin-allow-popups
  X-Permitted-Cross-Domain-Policies: none

/version.json
  Cache-Control: no-cache, no-store, must-revalidate
  Access-Control-Allow-Origin: *
/{EXE}
  Cache-Control: no-cache
  Content-Type: application/vnd.microsoft.portable-executable
/{LIN}
  Cache-Control: no-cache
  Content-Type: application/octet-stream
  Content-Disposition: attachment; filename="{LIN}"
"""


def sitemap_and_more():
    lm_path = ROOT / "tools" / "site_lastmod.json"
    lm = json.loads(lm_path.read_text()) if lm_path.exists() else {}
    urls = []
    for path, htm in sorted(PAGES.items()):
        if path == "/404/":
            continue
        h = hashlib.sha256(htm.encode()).hexdigest()
        old = lm.get(path) or {}
        if old.get("hash") != h:
            lm[path] = {"hash": h, "date": TODAY.isoformat()}
        urls.append(f"<url><loc>{HOST}{path}</loc><lastmod>{lm[path]['date']}</lastmod></url>")
    lm_path.write_text(json.dumps(lm, indent=1, sort_keys=True) + "\n")
    write("sitemap.xml", '<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">\n' + "\n".join(urls) + "\n</urlset>\n")
    write("robots.txt", f"User-agent: *\nAllow: /\nDisallow: /api/\n\nSitemap: {HOST}/sitemap.xml\n")
    write(INDEXNOW_KEY + ".txt", INDEXNOW_KEY)
    write(GOOGLE_FILE, "google-site-verification: " + GOOGLE_FILE)
    write("llms.txt", f"# Floppad\n\n> {SHORT}\n\nVersion {VER}, updated {UPDATED}. Free and open source (MIT). Windows 10 and 11, and Linux.\n\n"
          f"- [Download]({HOST}/download/)\n- [Features]({HOST}/features/)\n- [Replace Windows Notepad]({HOST}/replace-windows-notepad/)\n- [Patch notes]({HOST}/patch-notes/)\n- [Privacy policy]({HOST}/privacy/)\n- [Source code]({GITHUB})\n")
    write(".well-known/security.txt", f"Contact: {CONTACT}\nExpires: {(TODAY + datetime.timedelta(days=365)).isoformat()}T00:00:00.000Z\nPreferred-Languages: en, de\nCanonical: {HOST}/.well-known/security.txt\n")
    write("_headers", HEADERS)


def main():
    (OUT / "assets").mkdir(parents=True, exist_ok=True)
    write("assets/site.css", (SRC / "site.css").read_text(encoding="utf-8"))
    for f in ("kf-footer.css", "kf-footer.js"):
        write("assets/" + f, (SRC / f).read_text(encoding="utf-8"))
    icons()
    og_image()
    home(); download(); features(); replace_page(); patch_notes(); privacy(); legal(); contact(); not_found()
    for path, htm in PAGES.items():
        write("404.html" if path == "/404/" else (path.strip("/") + "/index.html" if path != "/" else "index.html"), htm)
    sitemap_and_more()
    print(f"site: {len(PAGES)} pages, version {VER}, Windows {SIZE}, Linux {LSIZE}")


if __name__ == "__main__":
    main()
