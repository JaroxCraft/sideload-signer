---
title: API
slug: docs/api
description: Sign apps from scripts and other programs.
---

Everything the web page does with apps also works from scripts.

## Get a token

Open **Settings → Access** and create a token. It is shown once, and a new one replaces it.

The token can read, sign and delete apps. It can't change settings or credentials.

## Read the reference

Your own instance has the full reference at `/api`, where you can also try every call. It always matches the version you run. Code generators can use `/api/openapi.json`.

## Sign an app

This script needs `curl` and `jq`. It uploads an IPA, signs it with the standard settings and prints the install page. Put your own address and [token](#get-a-token) into the first two lines.

```sh
BASE=https://signer.example.com
TOKEN=sls_…
AUTH="Authorization: Bearer $TOKEN"
TUS="Tus-Resumable: 1.0.0"

# Open an upload and send the file
UPLOAD=$BASE$(curl -sfX POST "$BASE/api/uploads?filename=app.ipa" -H "$AUTH" -H "$TUS" \
  -H "Upload-Length: $(wc -c < app.ipa | tr -d ' ')" -D - -o /dev/null |
  tr -d '\r' | awk 'tolower($1)=="location:"{print $2}')
curl -sfX PATCH "$UPLOAD" -H "$AUTH" -H "$TUS" -H "Upload-Offset: 0" \
  -H "Content-Type: application/offset+octet-stream" --data-binary @app.ipa

# Sign it and wait up to 50 seconds for the result
JOB=$(curl -sfX POST "$UPLOAD/finish" -H "$AUTH" --json '{}' | jq -r .job)
curl -sf "$BASE/api/jobs/$JOB?wait=50" -H "$AUTH" | jq '{state, error, page: .build.page_url}'
```

If signing takes longer, run the last command again.

To change settings, put them in the braces, for example `{"display_name": "My App"}`. Without a body, the app waits until you choose the settings on the page.

## Errors

Errors are JSON with a `detail` field that says what to do.

If your reverse proxy limits the size of requests, send the file in several pieces and raise `Upload-Offset` each time.
