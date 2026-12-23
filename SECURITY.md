# Security policy

Please report vulnerabilities privately through
[GitHub security advisories](https://github.com/JaroxCraft/sideload-signer/security/advisories/new)
instead of opening a public issue.

## Threat model

Sideload Signer holds an Apple Distribution certificate and an App Store Connect
API key with the Admin role. Anyone who can use the web UI can sign apps with
that identity and create App IDs and profiles in the account. Therefore:

* Run it on a private network or behind a VPN / access proxy. It is not designed
  for public exposure.
* While nothing is stored yet, the first visitor chooses the password, so open a new instance right away.
  Once it holds credentials, a token or apps, choosing one needs the one-time code from
  `/data/private/setup-code`.
* Use HTTPS for login and credential uploads.
  Restrict access to the `./data/` folder and backups. The service stores the signing
  credentials and certificate password in `/data/private`. Mount optional external
  secrets read-only for the container user (uid 1000).
* The install endpoints under `/i/<token>/` are public by design (iOS cannot
  log in); the 32-character random token per build is the secret. Deleting a
  build revokes its link.
* IPAs, tweaks and certificates are treated as hostile. Sizes, counts and depths are checked against
  the bounds in `src/limits.rs` before memory or time is spent. IPAs are never unpacked to disk.
* `X-Forwarded-For` and `X-Forwarded-Proto` are ignored unless the request comes from an address in
  `TRUSTED_PROXIES`.
* An API token can sign and delete apps but not read or change credentials. Only its hash is stored.
* API calls of the web page require a session cookie (`HttpOnly`, `SameSite=Lax`) and
  a custom
  `X-Requested-With` header, which cross-site forms cannot send.
