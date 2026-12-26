// /now/: the numbers of this site's live visitor counter (count.js). Only textContent, never HTML from outside.
(function () {
  "use strict";
  var $ = function (id) { return document.getElementById(id); }, names;
  try { names = new Intl.DisplayNames(["en"], { type: "region" }); } catch (e) {}
  function country(c) { if (c === "XX" || c === "T1" || !names) return "Unknown"; try { return names.of(c); } catch (e) { return c; } }
  function when(t) { return t ? new Date(t).toLocaleString(undefined, { day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" }) : ""; }
  function n(x) { return (x || 0).toLocaleString(); }
  function rows(id, list) {
    var box = $(id);
    box.textContent = "";
    if (!list.length) { box.textContent = "Nobody yet"; return; }
    list.forEach(function (r) {
      var d = document.createElement("div");
      d.className = "row";
      r.forEach(function (t) { var s = document.createElement("span"); s.textContent = t; d.appendChild(s); });
      box.appendChild(d);
    });
  }
  function by(o) { return Object.keys(o).sort(function (a, b) { return o[b] - o[a]; }); }
  if (!window.kfLive) { $("total").textContent = "?"; return; }
  window.kfLive.on(function (d) {
    $("total").textContent = n(d.total);
    rows("countries", by(d.countries).map(function (c) { return [country(c), n(d.countries[c])]; }));
    rows("pages", by(d.pages).slice(0, 12).map(function (p) { return [p === "/" ? "Home" : p, n(d.pages[p])]; }));
    if (d.month) {
      $("unique").textContent = n(d.month.uniques);
      $("visits").textContent = n(d.month.visits);
      rows("top", d.month.countries.slice(0, 30).map(function (r) { return [country(r[0]), n(r[2]), n(r[1])]; }));
    }
    if (d.records) {
      $("best").textContent = n(d.records.month); $("bestAt").textContent = when(d.records.monthAt);
      $("ever").textContent = n(d.records.all); $("everAt").textContent = when(d.records.allAt);
    }
  });
  setTimeout(function () { if ($("total").textContent === "...") $("total").textContent = "offline"; }, 8000);
})();
