"""App Store Connect API client (provisioning endpoints only).

Apple's server wants a short-lived login pass (a signed token) with every request; we make it
ourselves. We use only Python's built-in web tools plus the ``cryptography`` package for signing,
so there is no Apple SDK to keep up to date. If Apple is briefly busy we try again a few times:
reads are retried after any temporary failure, writes only after an explicit server error (a write
that timed out may still have succeeded).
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
TOKEN_LIFETIME_SECONDS = 1200  # Apple allows at most 20 minutes
TOKEN_RENEWAL_MARGIN_SECONDS = 60
API_AUDIENCE = "appstoreconnect-v1"
ES256_NUMBER_BYTES = 32  # size of each half of the signature, as Apple requires
MAX_ATTEMPTS = 4
# Apple replies "too busy" (429) or "server trouble" (5xx): try again later.
RETRYABLE_ERROR_CODES = {429, 500, 502, 503, 504}
PAGE_SIZE = "200"  # ask Apple for up to 200 items per page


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
    """Write bytes as URL-safe text (base64 without padding), as the login token needs."""
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


def _seconds_before_retry(attempt: int) -> int:
    """2, 4, 8 seconds: wait longer after each failed attempt."""
    return 2 * 2**attempt


class AppStoreConnectClient:
    """Talks to Apple's App Store Connect API: App IDs, devices, certificates and provisioning profiles."""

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

    # Sending requests

    def _bearer(self) -> str:
        """A login token for the API, reused until shortly before it expires."""
        now = time.time()
        if self._token and now < self._token_expiry - TOKEN_RENEWAL_MARGIN_SECONDS:
            return self._token
        self._token = self._new_token(now)
        self._token_expiry = now + TOKEN_LIFETIME_SECONDS
        return self._token

    def _new_token(self, now: float) -> str:
        """A JSON Web Token signed with our private key (ES256), as Apple requires."""
        header = _b64url(json.dumps({"alg": "ES256", "kid": self.key_id, "typ": "JWT"}).encode())
        claims = _b64url(
            json.dumps(
                {
                    "iss": self.issuer_id,  # who we are
                    "iat": int(now),  # issued at
                    "exp": int(now) + TOKEN_LIFETIME_SECONDS,  # expires at
                    "aud": API_AUDIENCE,  # who the token is for
                }
            ).encode()
        )
        der_signature = self._key.sign(f"{header}.{claims}".encode(), ec.ECDSA(hashes.SHA256()))
        # The signature is two big numbers, r and s; the token wants them as two fixed-size halves.
        r_value, s_value = decode_dss_signature(der_signature)
        signature = r_value.to_bytes(ES256_NUMBER_BYTES, "big") + s_value.to_bytes(ES256_NUMBER_BYTES, "big")
        return f"{header}.{claims}.{_b64url(signature)}"

    def request(
        self, method: str, path: str, params: dict[str, str] | None = None, body: dict[str, Any] | None = None
    ) -> dict[str, Any]:
        """Send one API call and return Apple's JSON answer. Retries temporary failures (see module docs)."""
        # Apple's "next page" links are already full web addresses.
        url = path if path.startswith("http") else API_ROOT + path
        if params:
            url += ("&" if "?" in url else "?") + urllib.parse.urlencode(params)
        payload = json.dumps(body).encode() if body is not None else None
        url_path = urllib.parse.urlsplit(url).path
        last_attempt = MAX_ATTEMPTS - 1
        for attempt in range(MAX_ATTEMPTS):
            started = time.monotonic()
            http_request = urllib.request.Request(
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
                with urllib.request.urlopen(http_request, timeout=self.timeout) as response:
                    response_body = response.read()
                milliseconds = (time.monotonic() - started) * 1000
                log.debug("ASC %s %s -> %s in %.0f ms", method, url_path, response.status, milliseconds)
                return json.loads(response_body) if response_body else {}
            except urllib.error.HTTPError as exc:
                error_body = exc.read().decode(errors="replace")
                log.debug("ASC %s %s -> %s", method, url_path, exc.code)
                if exc.code in RETRYABLE_ERROR_CODES and attempt < last_attempt:
                    time.sleep(_seconds_before_retry(attempt))
                    continue
                raise AppStoreConnectError(exc.code, error_body, method, url_path) from None
            except (urllib.error.URLError, TimeoutError) as exc:
                log.warning("ASC %s %s network error: %s", method, url_path, exc)
                # Only reads are safe to repeat: a write that timed out may still have happened.
                if method == "GET" and attempt < last_attempt:
                    time.sleep(_seconds_before_retry(attempt))
                    continue
                raise
        # The loop above always returns or raises; this line only satisfies the type checker.
        raise AssertionError("unreachable")

    def get_all(self, path: str, params: dict[str, str] | None = None, paged: bool = True) -> list[dict]:
        """Collect every page of a list. Some Apple lists do not accept a page size; pass ``paged=False`` for them."""
        query = dict(params or {})
        if paged:
            query.setdefault("limit", PAGE_SIZE)
        page = self.request("GET", path, query)
        items = list(page.get("data", []))
        while next_url := page.get("links", {}).get("next"):
            page = self.request("GET", next_url)
            items += page.get("data", [])
        return items

    # App IDs, capabilities, profiles, certificates and devices

    def find_bundle_id(self, identifier: str) -> dict | None:
        """The App ID with exactly this identifier, or None if there is none."""
        matches = self.get_all("/v1/bundleIds", {"filter[identifier]": identifier})
        return next((match for match in matches if match["attributes"]["identifier"] == identifier), None)

    def create_bundle_id(self, identifier: str, name: str) -> dict:
        body = {
            "data": {"type": "bundleIds", "attributes": {"identifier": identifier, "name": name, "platform": "IOS"}}
        }
        return self.request("POST", "/v1/bundleIds", body=body)["data"]

    def bundle_id_capabilities(self, bundle_id: str) -> set[str]:
        """The names of the capabilities already switched on for an App ID."""
        capabilities = self.get_all(f"/v1/bundleIds/{bundle_id}/bundleIdCapabilities", paged=False)
        return {capability["attributes"]["capabilityType"] for capability in capabilities}

    def enable_capability(self, bundle_id: str, capability: str) -> None:
        """Switch on a capability (such as push notifications) for an App ID."""
        body = {
            "data": {
                "type": "bundleIdCapabilities",
                "attributes": {"capabilityType": capability},
                "relationships": {"bundleId": {"data": {"type": "bundleIds", "id": bundle_id}}},
            }
        }
        self.request("POST", "/v1/bundleIdCapabilities", body=body)

    def bundle_id_profiles(self, bundle_id: str) -> list[dict]:
        """The profiles of an App ID."""
        return self.get_all(f"/v1/bundleIds/{bundle_id}/profiles", paged=False)

    def profile_certificate_ids(self, profile_id: str) -> set[str]:
        """The certificates a profile allows to sign with."""
        return self._related_ids(profile_id, "certificates")

    def profile_device_ids(self, profile_id: str) -> set[str]:
        """The devices a profile lets the app run on."""
        return self._related_ids(profile_id, "devices")

    def _related_ids(self, profile_id: str, relation: str) -> set[str]:
        return {item["id"] for item in self.get_all(f"/v1/profiles/{profile_id}/{relation}", paged=False)}

    def get_profile(self, profile_id: str) -> dict:
        """One provisioning profile, looked up by its id."""
        return self.request("GET", f"/v1/profiles/{profile_id}")["data"]

    def create_profile(
        self, name: str, profile_type: str, bundle_id: str, certificate_id: str, device_ids: list[str]
    ) -> dict:
        """Ask Apple for a new profile: for which app, signed with which certificate, for which devices."""
        body = {
            "data": {
                "type": "profiles",
                "attributes": {"name": name, "profileType": profile_type},
                "relationships": {
                    "bundleId": {"data": {"type": "bundleIds", "id": bundle_id}},
                    "certificates": {"data": [{"type": "certificates", "id": certificate_id}]},
                    "devices": {"data": [{"type": "devices", "id": device_id} for device_id in device_ids]},
                },
            }
        }
        return self.request("POST", "/v1/profiles", body=body)["data"]

    def delete_profile(self, profile_id: str) -> None:
        """Remove a provisioning profile from the Apple account."""
        self.request("DELETE", f"/v1/profiles/{profile_id}")

    def certificates(self) -> list[dict]:
        """Every signing certificate in the Apple account."""
        return self.get_all("/v1/certificates")

    def devices(self) -> list[dict]:
        """Enabled iOS/iPadOS devices."""
        devices = self.get_all("/v1/devices", {"filter[status]": "ENABLED"})
        # Keep only devices that are iPhones or iPads.
        return [device for device in devices if device["attributes"].get("platform") in {"IOS", "UNIVERSAL"}]
