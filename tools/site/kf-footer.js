/* KianFloppa universal footer v1.4.0 (2027-01-01: Impressum link on every site, KianFloppa only once; 1.3.3: the link list is a named navigation area; 1.3.2: optional data-by)
 *
 * One footer for every KianFloppa site. Add these three lines to a page and nothing else:
 *   <link rel="stylesheet" href="/shared/kf-footer.css">
 *   <footer id="kf-footer" data-links="Updates|/updates/;Sources|/sources/" data-note="Not affiliated with Embark Studios."></footer>
 *   <script src="/shared/kf-footer.js" defer></script>
 * data-links: "Label|href;Label|href" (only relative links or https links are used), keep it to 2-4 short labels
 * data-note:  one short line of site-specific small print (optional)
 * data-by:    the words before @KianFloppa (optional, default "Fan project by"; the tool sites use "Made by")
 *
 * Layout (3 short lines, same on phone and desktop):
 *   Fan project by @KianFloppa  [Patreon icon]
 *   site links
 *   contact email - small print - (c) year
 * The @KianFloppa link asks first ("leave this site?") before it opens the personal site.
 * Works with a strict Content Security Policy: no inline script, everything is built with textContent / DOM calls.
 */
(function () {
  "use strict";
  var HOME = "https://kianfloppa.pages.dev/";
  var PATREON = "https://www.patreon.com/c/kianfloppa";
  var EMAIL = "kianebusiness@proton.me";
  var IMPRINT = "https://mein.online-impressum.de/kianfloppa/"; // legal notice, required in Germany (section 5 DDG): one click away on every page
  var SVG = "http://www.w3.org/2000/svg";
  function okHref(h) { return /^(#|\/(?!\/)|https:\/\/)[^\s"'<>]*$/.test(h || ""); }
  function link(label, href, external) {
    var a = document.createElement("a");
    a.textContent = label;
    a.href = href;
    if (external) { a.target = "_blank"; a.rel = "noopener"; }
    return a;
  }
  function patreonIcon() {   // same Patreon mark as kianfloppa.pages.dev (assets/icons/patreon.svg), drawn in the text color so it stays grey
    var s = document.createElementNS(SVG, "svg");
    s.setAttribute("viewBox", "0 0 24 24"); s.setAttribute("width", "18"); s.setAttribute("height", "18"); s.setAttribute("aria-hidden", "true");
    var p = document.createElementNS(SVG, "path");
    p.setAttribute("d", "M22.957 7.21c-.004-3.064-2.391-5.576-5.191-6.482-3.478-1.125-8.064-.962-11.384.604C2.357 3.231 1.093 7.391 1.046 11.54c-.039 3.411.302 12.396 5.369 12.46 3.765.047 4.326-4.804 6.068-7.141 1.24-1.662 2.836-2.132 4.801-2.618 3.376-.836 5.678-3.501 5.673-7.031Z");
    s.appendChild(p);
    return s;
  }
  function confirmLeave(e) {
    e.preventDefault();
    var old = document.getElementById("kf-leave"); if (old) old.remove();
    var wrap = document.createElement("div"); wrap.id = "kf-leave"; wrap.className = "kf-leave";
    var box = document.createElement("div"); box.className = "kf-leave-box"; box.setAttribute("role", "dialog"); box.setAttribute("aria-modal", "true");
    var h = document.createElement("p"); h.className = "kf-leave-title"; h.textContent = "Open KianFloppa's personal site?";
    var t = document.createElement("p"); t.className = "kf-leave-text"; t.textContent = "You are leaving this site. It opens kianfloppa.pages.dev in a new tab.";
    var row = document.createElement("div"); row.className = "kf-leave-row";
    var stay = document.createElement("button"); stay.type = "button"; stay.className = "kf-stay"; stay.textContent = "Stay here";
    var go = document.createElement("button"); go.type = "button"; go.className = "kf-go"; go.textContent = "Open site";
    function close() { wrap.remove(); document.removeEventListener("keydown", onKey); }
    function onKey(k) { if (k.key === "Escape") close(); }
    stay.onclick = close;
    go.onclick = function () { window.open(HOME, "_blank", "noopener"); close(); };
    wrap.onclick = function (ev) { if (ev.target === wrap) close(); };
    document.addEventListener("keydown", onKey);
    row.appendChild(stay); row.appendChild(go);
    box.appendChild(h); box.appendChild(t); box.appendChild(row); wrap.appendChild(box);
    document.body.appendChild(wrap);
    go.focus();
  }
  function build(el) {
    el.classList.add("kf-footer");
    el.textContent = "";
    var by = document.createElement("p");
    by.className = "kf-by";
    by.appendChild(document.createTextNode((el.getAttribute("data-by") || "Fan project by").slice(0, 40) + " "));   // 1.3.2: data-by, e.g. "Made by" on the tool sites
    var me = link("@KianFloppa", HOME, false);
    me.className = "kf-name";
    me.addEventListener("click", confirmLeave);
    by.appendChild(me);
    var pat = document.createElement("a");
    pat.href = PATREON; pat.target = "_blank"; pat.rel = "noopener"; pat.className = "kf-patreon";
    pat.setAttribute("aria-label", "Patreon"); pat.title = "Patreon";
    pat.appendChild(patreonIcon());
    by.appendChild(pat);
    el.appendChild(by);
    var nav = document.createElement("nav");
    nav.className = "kf-links";
    nav.setAttribute("aria-label", "Site links");
    (el.getAttribute("data-links") || "").split(";").map(function (p) { return p.split("|"); })
      .filter(function (p) { return p.length === 2 && p[0].trim() && okHref(p[1].trim()); })
      .forEach(function (p) { var h = p[1].trim(); nav.appendChild(link(p[0].trim(), h, /^https:/.test(h))); });
    nav.appendChild(link("Impressum", IMPRINT, true)).title = "Legal notice (Impressum)";
    el.appendChild(nav);
    var small = document.createElement("p");
    small.className = "kf-note";
    var mail = link(EMAIL, "mailto:" + EMAIL, false);
    mail.className = "kf-mail";
    small.appendChild(mail);
    var note = el.getAttribute("data-note");
    small.appendChild(document.createTextNode(" · " + (note ? note + " " : "") + "© " + new Date().getFullYear()));
    el.appendChild(small);
  }
  function init() { var el = document.getElementById("kf-footer"); if (el) build(el); }
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", init); else init();
})();
