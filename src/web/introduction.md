Upload an IPA, sign it and get an install link, from your own scripts. Make a token in
[Settings, Access](/settings/access) and send it as `Authorization: Bearer <token>`. Every error is JSON with a
`detail` that says what to do.

## Sign your first app

Four commands for a terminal with curl and jq.

**1. Say who you are**

```bash
BASE=https://sign.example.com
FILE=app.ipa
TOKEN=sls_…
AUTH="Authorization: Bearer $TOKEN"
```

**2. Upload the IPA.** Open an upload, then send the file to the address you get back.

```bash
UPLOAD=$BASE$(curl -sf -X POST "$BASE/api/uploads?filename=$FILE" \
  -H "$AUTH" -H "Tus-Resumable: 1.0.0" \
  -H "Upload-Length: $(wc -c < $FILE | tr -d ' ')" \
  -o /dev/null -w '%header{location}')
curl -sf -X PATCH "$UPLOAD" --data-binary @$FILE \
  -H "$AUTH" -H "Tus-Resumable: 1.0.0" -H "Upload-Offset: 0" \
  -H "Content-Type: application/offset+octet-stream"
```

**3. Sign it.** The braces hold the settings. Empty means standard, which is right for almost every app.

```bash
JOB=$(curl -sf -X POST "$UPLOAD/finish" -H "$AUTH" --json '{}' | jq -r .job)
```

**4. Get the install link.** Waits until the app is signed. Open the link on your iPhone.

```bash
curl -sf "$BASE/api/jobs/$JOB?wait=50" -H "$AUTH" \
  | jq '{state, error, page: .build.page_url}'
```
