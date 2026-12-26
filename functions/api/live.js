// /api/live: WebSocket for the live visitor counter (a GET without upgrade returns the stats as JSON).
// Same counter worker as the other KianFloppa sites ("kianfloppa-live", Durable Object Presence), own stats "floppanotepad".
// The IP is passed to the counter only to build a daily one-way hash; it is never stored.
export async function onRequest({ request, env }) {
  if (!env.PRESENCE) return Response.json({ total: 0, countries: {}, pages: {} });
  const stub = env.PRESENCE.get(env.PRESENCE.idFromName("floppanotepad"));
  const url = new URL(request.url);
  const h = new Headers();
  for (const k of ["upgrade", "connection", "sec-websocket-key", "sec-websocket-version", "sec-websocket-extensions", "sec-websocket-protocol"]) {
    const v = request.headers.get(k); if (v) h.set(k, v);
  }
  h.set("x-country", request.cf?.country || "XX");
  // only plain page paths (letters, digits, / . _ -), so nothing else can reach the visitor lists
  const p = (url.searchParams.get("p") || "/").slice(0, 80);
  h.set("x-page", /^\/[A-Za-z0-9\/._-]*$/.test(p) ? p : "/");
  h.set("x-count", url.searchParams.get("r") === "1" ? "0" : "1");
  h.set("x-ip", request.headers.get("cf-connecting-ip") || "");
  h.set("x-ua", (request.headers.get("user-agent") || "").slice(0, 200));
  return stub.fetch(new Request(request.url, { method: "GET", headers: h }));
}
