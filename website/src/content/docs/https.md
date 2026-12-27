---
title: Set up HTTPS
slug: docs/https
description: Put Sideload Signer behind HTTPS with Tailscale, Caddy or nginx.
---

iOS only installs apps from an HTTPS address with a certificate it trusts. The address doesn't have to be public, but your iPhone must be able to open it.

Use a hostname of its own, such as `signer.example.com`. A path such as `example.com/signer` does not work.

Then open Sideload Signer at its new address and confirm it in [the setup](/docs/setup/#set-the-address). You can change it later as **Address of this site** in **Settings → Apps**.

## Tailscale

The easiest private option if you don't have a domain. Your iPhone and the server both need to be in your tailnet, with HTTPS certificates enabled in the Tailscale admin console.

```sh
tailscale serve --bg 8000
```

The command prints your `https://….ts.net` address.

## Caddy

Caddy gets and renews the certificate for you.

```txt title="Caddyfile"
signer.example.com {
    reverse_proxy 127.0.0.1:8000
}
```

If the hostname is not reachable from the internet, use a [DNS challenge](https://caddyserver.com/docs/automatic-https#dns-challenge) to get a certificate.

## nginx

nginx rejects large requests by default. Uploads arrive in 8 MiB pieces, so raise the limit. Tweak files are sent in one piece of up to 256 MiB.

```nginx title="signer.conf"
server {
    listen 443 ssl;
    server_name signer.example.com;

    ssl_certificate     /etc/ssl/signer/fullchain.pem;
    ssl_certificate_key /etc/ssl/signer/privkey.pem;

    client_max_body_size 300m;

    location / {
        proxy_pass http://127.0.0.1:8000;
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto $scheme;
        proxy_request_buffering off;
    }
}
```

## See real addresses in the log

Failed logins are logged with the address of your proxy. To log the visitor's address instead, tell the service which proxy it can believe:

```yaml title="compose.yaml"
environment:
  TRUSTED_PROXIES: 172.18.0.1
```

Use the address the container sees. To find it, enter a wrong password through your proxy and look for `Failed login from` in `docker compose logs`. Separate several addresses with commas.

List only your proxies. Anything else at a trusted address, such as another container, could fake the address in the log.

## Close the plain HTTP port

If the proxy runs on the same machine, make port 8000 reachable from there only. Change the port in `compose.yaml` and run `docker compose up -d` again:

```yaml title="compose.yaml"
ports:
  - "127.0.0.1:8000:8000"
```

## If you add a login in front

iOS can't log in while it downloads an app. If your proxy asks for a login, for example with Authelia or Cloudflare Access, let these paths through without one:

- `/i/*` for the install pages and downloads
- `/static/*` for their styles
