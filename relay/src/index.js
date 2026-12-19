// RemoteRust relay (Cloudflare Worker + Durable Object).
//
// It pairs two outgoing WebSocket connections by a 9-digit ID and passes bytes between them.
// The bytes are the Remote Desktop connection itself, which is already encrypted with TLS
// from one RemoteRust to the other, so the relay can't read the screen, keys or the code.
//
//   GET  /                          -> "RemoteRust relay is running" (to check the deploy)
//   WS   /v1/hello                  -> sends "remoterust-relay 1", then closes (the app's Test button)
//   WS   /v1/host/<id>?key=<k>      -> the sharing PC waits here for guests
//   WS   /v1/host/<id>/data/<sid>?key=<k> -> the sharing PC's side of one guest connection
//   WS   /v1/connect/<id>           -> a guest; HTTP 404 if that ID isn't sharing right now
//
// The first sharing PC to use an ID claims it with its key; others are refused (HTTP 403).

const VERSION = "remoterust-relay 1";
const ID_RE = /^[0-9]{9}$/;
const SID_RE = /^[0-9a-f]{32}$/;

export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    const parts = url.pathname.split("/").filter(Boolean);
    if (parts.length === 0) {
      return new Response("RemoteRust relay is running.\n", { headers: { "content-type": "text/plain" } });
    }
    if (parts[0] !== "v1") return new Response("Not found\n", { status: 404 });
    const upgrade = (request.headers.get("Upgrade") || "").toLowerCase() === "websocket";

    if (parts[1] === "hello" && parts.length === 2) {
      if (!upgrade) return new Response(VERSION + "\n");
      const pair = new WebSocketPair();
      pair[1].accept();
      pair[1].send(VERSION);
      pair[1].close(1000, "ok");
      return new Response(null, { status: 101, webSocket: pair[0] });
    }

    const id = parts[2] || "";
    if (!ID_RE.test(id)) return new Response("Bad ID\n", { status: 400 });
    if (!["host", "connect", "status"].includes(parts[1])) return new Response("Not found\n", { status: 404 });
    if (parts[1] !== "status" && !upgrade) return new Response("Expected a WebSocket\n", { status: 426 });
    const room = env.ROOMS.get(env.ROOMS.idFromName(id));
    return room.fetch(request);
  },
};

async function sha256(text) {
  const buf = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
  return [...new Uint8Array(buf)].map((b) => b.toString(16).padStart(2, "0")).join("");
}

function randomSid() {
  const b = new Uint8Array(16);
  crypto.getRandomValues(b);
  return [...b].map((x) => x.toString(16).padStart(2, "0")).join("");
}

export class Room {
  constructor(ctx, env) {
    this.ctx = ctx;
    // Guest bytes that arrive before the sharing PC has opened its side, per session.
    this.waiting = new Map();
  }

  async fetch(request) {
    const url = new URL(request.url);
    const parts = url.pathname.split("/").filter(Boolean); // v1 <kind> <id> [data <sid>]
    const kind = parts[1];

    if (kind === "status") {
      const online = this.ctx.getWebSockets("host").length > 0;
      return Response.json({ online });
    }

    if (kind === "host") {
      const key = url.searchParams.get("key") || "";
      if (key.length < 16 || key.length > 200) return new Response("Bad key\n", { status: 400 });
      const hash = await sha256(key);
      const owner = await this.ctx.storage.get("owner");
      if (owner && owner !== hash) return new Response("This ID belongs to another PC\n", { status: 403 });
      if (!owner) await this.ctx.storage.put("owner", hash);

      const pair = new WebSocketPair();
      if (parts[3] === "data") {
        const sid = parts[4] || "";
        if (!SID_RE.test(sid)) return new Response("Bad session\n", { status: 400 });
        const guest = this.ctx.getWebSockets("guest:" + sid)[0];
        if (!guest) return new Response("That guest has gone\n", { status: 410 });
        this.ctx.acceptWebSocket(pair[1], ["hostdata:" + sid]);
        for (const m of this.waiting.get(sid) || []) pair[1].send(m);
        this.waiting.delete(sid);
        return new Response(null, { status: 101, webSocket: pair[0] });
      }
      // A new waiting connection from the sharing PC replaces any old one.
      for (const old of this.ctx.getWebSockets("host")) {
        try { old.close(4000, "replaced"); } catch (_) {}
      }
      this.ctx.acceptWebSocket(pair[1], ["host"]);
      return new Response(null, { status: 101, webSocket: pair[0] });
    }

    if (kind === "connect") {
      const host = this.ctx.getWebSockets("host")[0];
      if (!host) return new Response("That ID isn't sharing right now\n", { status: 404 });
      const sid = randomSid();
      const pair = new WebSocketPair();
      this.ctx.acceptWebSocket(pair[1], ["guest:" + sid]);
      this.waiting.set(sid, []);
      host.send(JSON.stringify({ t: "open", sid }));
      return new Response(null, { status: 101, webSocket: pair[0] });
    }
    return new Response("Not found\n", { status: 404 });
  }

  peerOf(ws) {
    for (const tag of this.ctx.getTags(ws)) {
      if (tag.startsWith("guest:")) return { sid: tag.slice(6), other: this.ctx.getWebSockets("hostdata:" + tag.slice(6))[0], guest: true };
      if (tag.startsWith("hostdata:")) return { sid: tag.slice(9), other: this.ctx.getWebSockets("guest:" + tag.slice(9))[0], guest: false };
    }
    return null;
  }

  async webSocketMessage(ws, message) {
    const p = this.peerOf(ws);
    if (!p) return; // the waiting connection only sends keep-alives
    if (p.other) {
      try { p.other.send(message); } catch (_) { try { ws.close(1011, "peer gone"); } catch (_) {} }
    } else if (p.guest) {
      const q = this.waiting.get(p.sid);
      if (q && q.length < 256) q.push(message);
      else ws.close(1011, "the sharing PC didn't answer");
    }
  }

  async webSocketClose(ws, code, reason) {
    const p = this.peerOf(ws);
    if (p) {
      this.waiting.delete(p.sid);
      if (p.other) try { p.other.close(1000, "the other side left"); } catch (_) {}
    }
    try { ws.close(code === 1005 || code === 1006 ? 1000 : code, reason || ""); } catch (_) {}
  }

  async webSocketError(ws) {
    await this.webSocketClose(ws, 1011, "error");
  }
}
