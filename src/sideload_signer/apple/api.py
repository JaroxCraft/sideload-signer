"""App Store Connect API client (provisioning endpoints only).

Uses the standard library for HTTP and ``cryptography`` for the ES256 JWT, so there is no SDK
dependency to keep up to date. Reads are retried on transient failures; writes only on explicit
server errors (a write that timed out may still have succeeded).
"""

from __future__ import annotations

import base64
import json
import logging
import time
import urllib.error
import urllib.parse
import urllib.request
from typing import Any

from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.hazmat.primitives.asymmetric.utils import decode_dss_signature

log = logging.getLogger(__name__)

API_ROOT = "https://api.appstoreconnect.apple.com"
TOKEN_LIFETIME = 1200  # seconds; Apple allows at most 20 minutes
RETRY_STATUS = {429, 500, 502, 503, 504}


class AppStoreConnectError(RuntimeError):
    """An error response from the API, with Apple's error code and detail when available."""

    def __init__(self, status: int, body: str, method: str = "", path: str = ""):
        self.status = status
        self.body = body
        self.code = ""
        self.detail = body[:300]
        try:
            first = json.loads(body)["errors"][0]
            self.code = first.get("code", "")
            self.detail = first.get("detail") or first.get("title") or self.detail
        except (ValueError, KeyError, IndexError, TypeError):
            pass
        super().__init__(f"App Store Connect {method} {path} failed ({status} {self.code}): {self.detail}")


def _b64url(data: bytes) -> str:
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


class AppStoreConnectClient:
    def __init__(self, key_id: str, issuer_id: str, private_key_pem: bytes, timeout: float = 60.0):
        key = serialization.load_pem_private_key(private_key_pem, password=None)
        if not isinstance(key, ec.EllipticCurvePrivateKey) or not isinstance(key.curve, ec.SECP256R1):
            raise ValueError("The App Store Connect key must be an EC P-256 private key (.p8)")
        self._key = key
        self.key_id = key_id
        self.issuer_id = issuer_id
        self.timeout = timeout
        self._token = ""
        self._token_expiry = 0.0

    # --- transport ---------------------------------------------------------------------------

    def _bearer(self) -> str:
        now = time.time()
        if self._token and now < self._token_expiry - 60:
            return self._token
        header = _b64url(json.dumps({"alg": "ES256", "kid": self.key_id, "typ": "JWT"}).encode())
        claims = _b64url(
            json.dumps(
                {
                    "iss": self.issuer_id,
                    "iat": int(now),
                    "exp": int(now) + TOKEN_LIFETIME,
                    "aud": "appstoreconnect-v1",
                }
            ).encode()
        )
        der = self._key.sign(f"{header}.{claims}".encode(), ec.ECDSA(hashes.SHA256()))
        r, s = decode_dss_signature(der)
        self._token = f"{header}.{claims}.{_b64url(r.to_bytes(32, 'big') + s.to_bytes(32, 'big'))}"
        self._token_expiry = now + TOKEN_LIFETIME
        return self._token

    def request(
        self, method: str, path: str, params: dict[str, str] | None = None, body: dict[str, Any] | None = None
    ) -> dict[str, Any]:
        url = path if path.startswith("http") else API_ROOT + path
        if params:
            url += ("&" if "?" in url else "?") + urllib.parse.urlencode(params)
        payload = json.dumps(body).encode() if body is not None else None
        short = urllib.parse.urlsplit(url).path
        for attempt in range(4):
            started = time.monotonic()
            req = urllib.request.Request(
                url,
                data=payload,
                method=method,
                headers={
                    "Authorization": f"Bearer {self._bearer()}",
                    "Content-Type": "application/json",
                    "User-Agent": "sideload-signer",
                },
            )
            try:
                with urllib.request.urlopen(req, timeout=self.timeout) as resp:
                    raw = resp.read()
                log.debug("ASC %s %s -> %s in %.0f ms", method, short, resp.status, (time.monotonic() - started) * 1000)
                return json.loads(raw) if raw else {}
            except urllib.error.HTTPError as exc:
                err_body = exc.read().decode(errors="replace")
                log.debug("ASC %s %s -> %s", method, short, exc.code)
                if exc.code in RETRY_STATUS and attempt < 3:
                    time.sleep(2 * 2**attempt)
                    continue
                raise AppStoreConnectError(exc.code, err_body, method, short) from None
            except (urllib.error.URLError, TimeoutError) as exc:
                log.warning("ASC %s %s network error: %s", method, short, exc)
                if method == "GET" and attempt < 3:
                    time.sleep(2 * 2**attempt)
                    continue
                raise
        raise AssertionError("unreachable")

    def get_all(self, path: str, params: dict[str, str] | None = None, paged: bool = True) -> list[dict]:
        """Collect every page. Relationship paths (``/v1/x/{id}/y``) reject ``limit``: pass ``paged=False``."""
        query = dict(params or {})
        if paged:
            query.setdefault("limit", "200")
        doc = self.request("GET", path, query)
        data = list(doc.get("data", []))
        while next_url := doc.get("links", {}).get("next"):
            doc = self.request("GET", next_url)
            data += doc.get("data", [])
        return data

    # --- resources ---------------------------------------------------------------------------

    def find_bundle_id(self, identifier: str) -> dict | None:
        matches = self.get_all("/v1/bundleIds", {"filter[identifier]": identifier})
        return next((b for b in matches if b["attributes"]["identifier"] == identifier), None)

    def create_bundle_id(self, identifier: str, name: str) -> dict:
        body = {
            "data": {"type": "bundleIds", "attributes": {"identifier": identifier, "name": name, "platform": "IOS"}}
        }
        return self.request("POST", "/v1/bundleIds", body=body)["data"]

    def bundle_id_capabilities(self, bundle_id: str) -> set[str]:
        caps = self.get_all(f"/v1/bundleIds/{bundle_id}/bundleIdCapabilities", paged=False)
        return {c["attributes"]["capabilityType"] for c in caps}

    def enable_capability(self, bundle_id: str, capability: str) -> None:
        body = {
            "data": {
                "type": "bundleIdCapabilities",
                "attributes": {"capabilityType": capability},
                "relationships": {"bundleId": {"data": {"type": "bundleIds", "id": bundle_id}}},
            }
        }
        self.request("POST", "/v1/bundleIdCapabilities", body=body)

    def bundle_id_profiles(self, bundle_id: str) -> list[dict]:
        """Profiles of an App ID, each annotated with ``_certificate_ids`` and ``_device_ids``."""
        profiles = self.get_all(f"/v1/bundleIds/{bundle_id}/profiles", paged=False)
        for profile in profiles:
            pid = profile["id"]
            profile["_certificate_ids"] = {
                c["id"] for c in self.get_all(f"/v1/profiles/{pid}/certificates", paged=False)
            }
            profile["_device_ids"] = {d["id"] for d in self.get_all(f"/v1/profiles/{pid}/devices", paged=False)}
        return profiles

    def get_profile(self, profile_id: str) -> dict:
        return self.request("GET", f"/v1/profiles/{profile_id}")["data"]

    def create_profile(
        self, name: str, profile_type: str, bundle_id: str, certificate_id: str, device_ids: list[str]
    ) -> dict:
        body = {
            "data": {
                "type": "profiles",
                "attributes": {"name": name, "profileType": profile_type},
                "relationships": {
                    "bundleId": {"data": {"type": "bundleIds", "id": bundle_id}},
                    "certificates": {"data": [{"type": "certificates", "id": certificate_id}]},
                    "devices": {"data": [{"type": "devices", "id": d} for d in device_ids]},
                },
            }
        }
        return self.request("POST", "/v1/profiles", body=body)["data"]

    def delete_profile(self, profile_id: str) -> None:
        self.request("DELETE", f"/v1/profiles/{profile_id}")

    def certificates(self) -> list[dict]:
        return self.get_all("/v1/certificates")

    def devices(self) -> list[dict]:
        """Enabled iOS/iPadOS devices."""
        devices = self.get_all("/v1/devices", {"filter[status]": "ENABLED"})
        return [d for d in devices if d["attributes"].get("platform") in {"IOS", "UNIVERSAL"}]
