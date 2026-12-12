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
* Mount secrets read-only and give the container user (uid 1000) exclusive read
  access.
* The install endpoints under `/i/<token>/` are public by design (iOS cannot
  log in); the 32-character random token per build is the secret. Deleting a
  build revokes its link.
* Logged-in API calls require a session cookie (`HttpOnly`, `SameSite=Lax`) and
  a custom
  `X-Requested-With` header, which cross-site forms cannot send.
