// Live visitor counter without anything on screen (shared by the KianFloppa sites, 2026-12-26). While a page is visible it
// keeps one connection to /api/live; the numbers are on /now/ (hidden: not linked, not in search engines).
// Nothing is stored in the browser: no cookies, no IDs.
(function () {
  "use strict";
  if (!("WebSocket" in window) || window.top !== window.self || /^\/overlay\//.test(location.pathname)) return;
  var ws = null, ping = null, timer = null, rest = null, tries = 0, counted = false, heard = 0, subs = [], last = null;
  window.kfLive = { on: function (f) { subs.push(f); if (last) f(last); } };
  function connect() {
    clearTimeout(timer);
    if (document.visibilityState === "hidden" || ws && ws.readyState < 2) return;
    var s;
    try { s = new WebSocket((location.protocol === "https:" ? "wss://" : "ws://") + location.host + "/api/live?p=" + encodeURIComponent(location.pathname) + (counted ? "&r=1" : "")); }
    catch (e) { return; }
    ws = s;
    s.onopen = function () {
      tries = 0; counted = true; heard = Date.now();
      clearInterval(ping);
      ping = setInterval(function () { if (Date.now() - heard > 50000) s.close(); else s.send("ping"); }, 20000);
    };
    s.onmessage = function (e) {
      heard = Date.now();
      if (e.data === "pong") return;
      try { last = JSON.parse(e.data); } catch (x) { return; }
      subs.forEach(function (f) { f(last); });
    };
    s.onclose = function () {
      if (ws !== s) return;
      ws = null;
      clearInterval(ping);
      // a site without the counter must not be asked forever
      if (tries < (counted ? 12 : 3)) timer = setTimeout(connect, Math.min(60000, 2000 * Math.pow(2, tries++)));
    };
  }
  function leave() { clearTimeout(timer); clearInterval(ping); if (ws) { var s = ws; ws = null; s.close(1000); } }
  document.addEventListener("visibilitychange", function () {
    clearTimeout(rest);
    if (document.visibilityState === "hidden") rest = setTimeout(leave, 30000); else { tries = 0; connect(); }
  });
  addEventListener("pagehide", leave);
  addEventListener("pageshow", function (e) { if (e.persisted) connect(); });
  connect();
})();
