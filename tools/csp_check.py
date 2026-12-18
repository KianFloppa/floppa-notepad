#!/usr/bin/env python3
"""CSP check (same file in all four site repos, keep them equal).

1. Lint (no browser, a second): every HTML file, language copies included, must work without 'unsafe-inline':
   no inline event handlers (onclick="..." etc.) and no javascript: links. Inline <script> blocks are fine: the
   middleware (functions/_middleware.js) gives each page a new nonce and puts it on them.
2. Browser: opens every page in headless Chrome under the policy and lists anything it blocks.
   Without --url it serves the folder itself with the CSP from _headers (rule /*) and adds a nonce to inline
   scripts like the middleware does. With --url it checks a running copy instead (`npx wrangler pages dev .`
   or a preview deployment), so the real middleware and every path's own policy are tested.

    pip install playwright && python3 -m playwright install chromium   # once
    python3 tools/csp_check.py [site-folder] [max-pages]
    python3 tools/csp_check.py --lint [site-folder]            # only step 1 (used by the builds)
    python3 tools/csp_check.py --url http://127.0.0.1:8788 [site-folder] [max-pages]

Run it before changing _headers or adding anything that loads from another address (script, font, image,
frame, fetch, WebSocket). Exit code 1 if the lint finds something or anything was blocked.
"""
import asyncio, base64, collections, functools, http.server, os, re, secrets, sys, threading

args = sys.argv[1:]
LINT_ONLY = "--lint" in args
BASE = None
if "--url" in args:
    i = args.index("--url"); BASE = args[i + 1].rstrip("/"); del args[i:i + 2]
args = [a for a in args if a != "--lint"]
ROOT = os.path.abspath(args[0] if args else os.path.join(os.path.dirname(__file__), ".."))
LIMIT = int(args[1]) if len(args) > 1 else 0
_HDR = open(os.path.join(ROOT, "_headers"), encoding="utf-8").read()
CSP = re.search(r"Content-Security-Policy: ([^\n]+)", _HDR).group(1).strip()
# 2026-11-30: every page gets the policy of its own _headers rule (like Cloudflare: the most specific one that sets
# one, e.g. /play/*, /bench/*, /vip/*); before, every page was checked with the /* policy, so /bench/ (it starts the
# engine on load, which needs 'wasm-unsafe-eval' from /bench/*) showed a block that the live page doesn't have.
RULES = []      # (path prefix, exact?, policy)
for _blk in re.split(r"\n(?=/)", "\n" + _HDR):
    _blk = _blk.strip("\n")
    _m = re.search(r"^\s+Content-Security-Policy: ([^\n]+)", _blk, re.M)
    if _blk.startswith("/") and _m:
        _pat = _blk.split("\n", 1)[0].strip()
        RULES.append((_pat[:-1] if _pat.endswith("*") else _pat, not _pat.endswith("*"), _m.group(1).strip()))

def csp_for(url_path):
    best, n = CSP, -1
    for pre, exact, pol in RULES:
        if (url_path == pre if exact else url_path.startswith(pre)) and len(pre) > n:
            best, n = pol, len(pre)
    return best
SKIP = {".git", "tools", "functions", ".github", "worker", "node_modules", "notify", "dist", ".well-known", "docs"}
LANG = {"cs", "da", "et", "fi", "fr", "is", "it", "lb", "lt", "lv", "nb", "nl", "pl", "rm", "zh", "de", "sv", "uk", "ja"}
HANDLER = re.compile(r"<[a-zA-Z][^>]*?\son[a-z]+\s*=", re.S)
JSLINK = re.compile(r"""\s(?:href|src|action|formaction)\s*=\s*["']?\s*javascript:""", re.I)
INLINE = re.compile(r"<script\b(?![^>]*\ssrc\s*=)", re.I)

def lint():
    bad = []
    for dp, dn, fn in os.walk(ROOT):
        dn[:] = [d for d in dn if d not in SKIP]
        for f in fn:
            if not f.endswith((".html", ".htm")):
                continue
            p = os.path.join(dp, f)
            s = open(p, encoding="utf-8", errors="ignore").read()
            s = re.sub(r"<script\b[^>]*>.*?</script>|<style\b[^>]*>.*?</style>|<!--.*?-->", "", s, flags=re.S | re.I)
            for rx, what in ((HANDLER, "inline event handler (on...=)"), (JSLINK, "javascript: link")):
                m = rx.search(s)
                if m:
                    bad.append(f"{os.path.relpath(p, ROOT)}: {what}: {m.group(0)[-80:]!r}")
    for b in bad[:40]:
        print("  LINT", b)
    print("lint OK: no inline handlers or javascript: links" if not bad else f"lint: {len(bad)} file(s) need a fix (move the code into a <script> or a .js file)")
    return not bad

class Handler(http.server.SimpleHTTPRequestHandler):
    # like functions/_middleware.js: a new nonce per page, on every inline <script>
    def send_head(self):
        path = self.translate_path(self.path)
        if os.path.isdir(path):
            path = os.path.join(path, "index.html")
        policy = csp_for(self.path.split("?", 1)[0])
        if not path.endswith(".html") or not os.path.isfile(path):
            self._csp = policy
            return super().send_head()
        nonce = base64.b64encode(secrets.token_bytes(18)).decode()
        body = INLINE.sub(lambda m: m.group(0) + f' nonce="{nonce}"', open(path, encoding="utf-8", errors="ignore").read()).encode()
        self._csp = re.sub(r"(script-src[^;]*)", lambda m: m.group(1).replace(" 'unsafe-inline'", "") + f" 'nonce-{nonce}'", policy, count=1)
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        import io
        return io.BytesIO(body)
    def end_headers(self):
        self.send_header("Content-Security-Policy", getattr(self, "_csp", CSP))
        super().end_headers()
    def log_message(self, *a):
        pass

def serve():
    srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Handler, directory=ROOT))
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    return f"http://127.0.0.1:{srv.server_address[1]}"

def page_list():
    out = []
    for dp, dn, fn in os.walk(ROOT):
        dn[:] = [d for d in dn if d not in SKIP and not (dp == ROOT and d in LANG)]
        if "index.html" in fn:
            rel = os.path.relpath(dp, ROOT)
            out.append("/" if rel == "." else "/" + rel.replace(os.sep, "/") + "/")
    out.sort()
    return out[:LIMIT] if LIMIT else out

async def main():
    from playwright.async_api import async_playwright
    base, pages, found = BASE or serve(), page_list(), collections.defaultdict(set)
    init = ("window.__csp=[];document.addEventListener('securitypolicyviolation',e=>window.__csp.push("
            "[e.effectiveDirective,e.blockedURI,(e.sourceFile||'').split('/').pop()+':'+e.lineNumber]));")
    async with async_playwright() as p:
        exe = next((x for x in ("/usr/bin/google-chrome", "/usr/bin/chromium") if os.path.exists(x)), None)
        browser = await p.chromium.launch(**({"executable_path": exe} if exe else {}), args=["--no-sandbox"])
        queue = list(pages)
        async def work():
            ctx = await browser.new_context(viewport={"width": 1600, "height": 1000})
            await ctx.add_init_script(init)
            pg = await ctx.new_page()
            while queue:
                u = queue.pop()
                try:
                    # /play/ starts the game on load; the game itself runs under /play/'s own policy in _headers
                    await pg.goto(base + u + ("?info=1" if u == "/play/" else ""), wait_until="load", timeout=30000)
                    await pg.wait_for_timeout(1000)
                    await pg.mouse.wheel(0, 4000)
                    await pg.wait_for_timeout(400)
                    for d, uri, src in await pg.evaluate("window.__csp||[]"):
                        found[(d, uri)].add(f"{u} ({src})")
                except Exception as e:
                    found[("page-error", str(e)[:60])].add(u)
            await ctx.close()
        await asyncio.gather(*[work() for _ in range(6)])
        await browser.close()
    print(f"{len(pages)} pages checked on {base} ({'its own headers' if BASE else 'policy from _headers'})")
    for (d, uri), where in sorted(found.items(), key=lambda x: -len(x[1])):
        print(f"  BLOCKED {d}: {uri}  on {len(where)} page(s), e.g. {sorted(where)[:3]}")
    print("OK: nothing blocked" if not found else f"{len(found)} problem(s)")
    return not found

ok = lint()
if not LINT_ONLY:
    ok = asyncio.run(main()) and ok
sys.exit(0 if ok else 1)
