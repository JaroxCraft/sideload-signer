# API

Everything the web page does with apps is also possible from scripts.

1. Open **Settings**, **Access** and create a token. It is shown once; creating another one replaces it.
2. Open **API** (`/api`) on your instance for the full reference. Every call can be tried out there with
   your login. The page is made from the code, so it always fits the version you run.
3. `/api/openapi.json` is the same reference as an OpenAPI 3.1 file, for code generators and API clients.

Requests carry the token as `Authorization: Bearer <token>`. Errors are JSON with a `detail` for people.

## Upload, sign, get the link

```sh
BASE=https://sign.example.com
AUTH="Authorization: Bearer $TOKEN"
TUS="Tus-Resumable: 1.0.0"

UPLOAD=$BASE$(curl -sfX POST "$BASE/api/uploads?filename=app.ipa" -H "$AUTH" -H "$TUS" \
  -H "Upload-Length: $(wc -c < app.ipa | tr -d ' ')" -D - -o /dev/null |
  tr -d '\r' | awk 'tolower($1)=="location:"{print $2}')
curl -sfX PATCH "$UPLOAD" -H "$AUTH" -H "$TUS" -H "Upload-Offset: 0" \
  -H "Content-Type: application/offset+octet-stream" --data-binary @app.ipa
JOB=$(curl -sfX POST "$UPLOAD/finish" -H "$AUTH" --json '{}' | jq -r .job)
curl -sf "$BASE/api/jobs/$JOB?wait=50" -H "$AUTH" | jq '{state, error, page: .build.page_url}'
```

`{}` signs with the recommended settings. Put others there, such as `{"display_name": "My App"}`, or leave
out the body to choose them on the page. If signing takes longer than `wait`, ask again.

## What a token can do

It reads, signs and deletes apps. It cannot change settings, credentials or the token itself; that needs a
login in the browser. Only a hash of it is stored. Changing the login password does not revoke it.
