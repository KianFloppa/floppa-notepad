#!/usr/bin/env python3
"""Indexing check for a KianFloppa website (see INDEXING.md).
    python3 tools/seo_check.py [site-folder]      # run on the built folder if the site has a build step
Checks every page for title, description, canonical, language, previews, one h1 and image alt text,
then the sitemap, robots.txt, llms.txt and IndexNow key. Exit code 1 if a required item is missing."""
import os, re, sys, json, collections, html
ROOT = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 else os.path.join(os.path.dirname(__file__), ".."))
LANG = {"cs","da","et","fi","fr","is","it","lb","lt","lv","nb","nl","pl","rm","zh","de","sv","uk","ja"}
SKIP = {".git","tools","functions",".github","worker","node_modules","notify","dist",".well-known"}
home = open(os.path.join(ROOT, "index.html"), encoding="utf-8", errors="replace").read()
HOST = re.search(r'<link rel="canonical" href="(https://[^/"]+)', home).group(1)
must, should = collections.defaultdict(list), collections.defaultdict(list)
pages, titles, descs = [], collections.defaultdict(list), collections.defaultdict(list)
for dp, dn, fn in os.walk(ROOT):
    dn[:] = [d for d in dn if d not in SKIP]
    if "index.html" not in fn:
        continue
    rel = "/" + os.path.relpath(dp, ROOT).replace(os.sep, "/").strip(".") + "/"
    rel = rel.replace("//", "/")
    lang = rel.split("/")[1] in LANG
    t = open(os.path.join(dp, "index.html"), encoding="utf-8", errors="replace").read()
    h = t.split("</head>", 1)[0]
    noindex = bool(re.search(r'name="robots"[^>]*noindex', h))
    pages.append((rel, noindex))
    if noindex:
        continue
    ti = re.search(r"<title>(.*?)</title>", h, re.S); de = re.search(r'<meta name="description" content="([^"]*)"', h)
    ca = re.search(r'<link rel="canonical" href="([^"]*)"', h)
    if not ti: must["no <title>"].append(rel)
    else:
        titles[ti.group(1).strip()].append(rel)
        if not lang and len(html.unescape(ti.group(1).strip())) > 70: should["title over 70 characters"].append(rel)
    if not de: must["no meta description"].append(rel)
    else:
        descs[de.group(1)].append(rel)
        dl = len(html.unescape(de.group(1)))
        if not lang and not 50 <= dl <= 170: should["description not 50-170 characters"].append(f"{rel} ({dl})")
    if not ca: must["no canonical"].append(rel)
    elif ca.group(1) != HOST + rel: must["canonical is not the page's own address"].append(f"{rel} -> {ca.group(1)}")
    if not re.search(r"<html[^>]+lang=", t[:600]): must["no <html lang>"].append(rel)
    if "og:image" not in h: must["no og:image"].append(rel)
    if "twitter:card" not in h: should["no twitter:card"].append(rel)
    # 2026-11-30: tools/pages.py alone writes the pages with empty top bar / footer markers; tools/build.py fills them
    # (and adds the login script, ?v= links and WebP pictures). A page committed in between had no top bar or footer.
    if re.search(r"<!--HEADER:[^>]*--><!--/HEADER-->|<!--FOOTER--><!--/FOOTER-->", t):
        must["no top bar / footer (run tools/build.py after tools/pages.py)"].append(rel)
    if not lang and len(re.findall(r"<h1[\s>]", t)) != 1: should["not exactly one <h1>"].append(rel)
    if not lang and re.search(r"<img(?![^>]*\salt=)[^>]*>", t): should["image without alt text"].append(rel)
    for m in re.finditer(r'<script type="application/ld\+json">(.*?)</script>', t, re.S):
        try: json.loads(m.group(1))
        except Exception: must["broken JSON-LD"].append(rel)
for k, v in titles.items():
    en = [x for x in v if x.split("/")[1] not in LANG]   # untranslated copies are tracked in TRANSLATE_LATER.md
    if len(en) > 1: should["duplicate title"].append(f"{k[:50]!r} on {en[:3]}")
sm = open(os.path.join(ROOT, "sitemap.xml"), encoding="utf-8").read() if os.path.exists(os.path.join(ROOT, "sitemap.xml")) else ""
locs = {l.replace(HOST, "") for l in re.findall(r"<loc>([^<]+)</loc>", sm)}
if not sm: must["no sitemap.xml"].append("/")
for rel, noindex in pages:
    if noindex and rel in locs: must["noindex page in sitemap"].append(rel)
# pages that _redirects sends elsewhere are never served, and some sites skip a few pages on purpose (build_seo SKIP)
redirected = set()
if os.path.exists(os.path.join(ROOT, "_redirects")):
    for line in open(os.path.join(ROOT, "_redirects"), encoding="utf-8"):
        p = line.split()
        if p and not p[0].startswith("#"):
            redirected.add(p[0].rstrip("/") + "/")
def is_redirected(r):
    return r in redirected or any(x.startswith("/:lang/") and r.split("/", 2)[-1] == x.split("/", 2)[-1] for x in redirected)
skip = ()
if os.path.exists(os.path.join(ROOT, "tools", "build_seo.py")):
    m = re.search(r"^SKIP = \(([^)]*)\)", open(os.path.join(ROOT, "tools", "build_seo.py"), encoding="utf-8").read(), re.M)
    if m: skip = tuple("/" + s.strip(" '\"") for s in m.group(1).split(",") if s.strip())
def skipped(r):
    parts = r.split("/")
    base = "/" + "/".join(parts[2:]) if len(parts) > 2 and parts[1] in LANG else r
    return any(base.startswith(s) for s in skip)
missing = [r for r, n in pages if not n and r not in locs and "/page/" not in r and r != "/404.html" and not is_redirected(r) and not skipped(r)]
if sm and missing: should["indexable page not in sitemap"] += missing
rb = open(os.path.join(ROOT, "robots.txt"), encoding="utf-8").read() if os.path.exists(os.path.join(ROOT, "robots.txt")) else ""
if f"Sitemap: {HOST}/sitemap.xml" not in rb: must["robots.txt has no Sitemap line"].append("/robots.txt")
if "Disallow: /api/" not in rb: should["robots.txt does not block /api/"].append("/robots.txt")
if not os.path.exists(os.path.join(ROOT, "llms.txt")): should["no llms.txt"].append("/llms.txt")
if not [f for f in os.listdir(ROOT) if re.fullmatch(r"[0-9a-f]{32}\.txt", f)]: should["no IndexNow key file"].append("/")
idx = sum(1 for _, n in pages if not n)
print(f"{HOST}: {len(pages)} pages, {idx} indexable, sitemap {len(locs)} URLs")
for label, box in (("MUST FIX", must), ("SHOULD FIX", should)):
    for k, v in box.items():
        print(f"  {label}: {k} ({len(v)}) e.g. {v[:4]}")
print("OK: all required items present" if not must else f"{len(must)} required item(s) missing")
if os.environ.get("GITHUB_ACTIONS"):   # show the result on the GitHub run page (see INDEXING.md)
    for k, v in must.items():
        print(f"::error title=Indexing: must fix::{k} ({len(v)} page(s)), e.g. {', '.join(map(str, v[:5]))}")
    if should:
        print("::notice title=Indexing: polish::" + "; ".join(f"{k} ({len(v)})" for k, v in should.items()))
sys.exit(1 if must else 0)
