# RemoteRust relay

A tiny Cloudflare Worker that lets two RemoteRust apps find each other by a 9-digit ID
("connect by ID", like AnyDesk). You deploy it once to your own free Cloudflare account.

## Deploy

1. Make a free account at dash.cloudflare.com.
2. Install Node.js from nodejs.org.
3. In this folder, run:

       npx wrangler login
       npx wrangler deploy

   The last line it prints is your relay's address, like
   `https://remoterust-relay.<your-subdomain>.workers.dev`.
4. In RemoteRust on both PCs: Settings > Connect by ID > paste the address > Test.

Opening the address in a browser shows "RemoteRust relay is running."

## What it does

- The sharing PC keeps one WebSocket open to the relay under its ID. The first PC to use an ID
  claims it with a secret key; other PCs can't take it over.
- A guest connects to the same ID. The relay tells the sharing PC, which opens a second
  WebSocket for that guest, and the relay passes bytes between the two.
- The bytes are the Remote Desktop connection itself, encrypted with TLS between the two
  RemoteRust apps. The relay can't see the screen, the keys or the access code, and the guest
  still needs the user name, the code and the sharing person's OK.

It uses a SQLite-backed Durable Object (allowed on the free plan) and WebSocket hibernation,
so a PC waiting for guests costs almost nothing while idle.

## Try it locally

    npx wrangler dev

then use `http://127.0.0.1:8787` as the relay address (plain http only works for this PC).
