"""Minimal App Store Connect API client (stdlib HTTP + cryptography for the ES256 JWT)."""
from __future__ import annotations

import base64
import json
import time
import urllib.error
import urllib.parse
import urllib.request

from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.hazmat.primitives.asymmetric.utils import decode_dss_signature

API = "https://api.appstoreconnect.apple.com"


class AscError(RuntimeError):
    def __init__(self, status: int, body: str):
        super().__init__(f"App Store Connect API error {status}: {body[:500]}")
        self.status = status
        self.body = body


def _b64(data: bytes) -> str:
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


class Asc:
    def __init__(self, key_id: str, issuer_id: str, key_pem: bytes):
        self.key_id = key_id
        self.issuer_id = issuer_id
        key = serialization.load_pem_private_key(key_pem, password=None)
        if not isinstance(key, ec.EllipticCurvePrivateKey):
            raise ValueError("App Store Connect key must be an EC (P-256) private key")
        self.key = key
        self._token = ""
        self._token_exp = 0

    def _jwt(self) -> str:
        now = int(time.time())
        if self._token and now < self._token_exp - 60:
            return self._token
        header = _b64(json.dumps({"alg": "ES256", "kid": self.key_id, "typ": "JWT"}).encode())
        claims = _b64(json.dumps({"iss": self.issuer_id, "iat": now, "exp": now + 1200,
                                  "aud": "appstoreconnect-v1"}).encode())
        der = self.key.sign(f"{header}.{claims}".encode(), ec.ECDSA(hashes.SHA256()))
        r, s = decode_dss_signature(der)
        sig = r.to_bytes(32, "big") + s.to_bytes(32, "big")
        self._token = f"{header}.{claims}.{_b64(sig)}"
        self._token_exp = now + 1200
        return self._token

    def request(self, method: str, path: str, params: dict | None = None, body: dict | None = None) -> dict:
        url = path if path.startswith("http") else API + path
        if params:
            url += "?" + urllib.parse.urlencode(params)
        data = json.dumps(body).encode() if body is not None else None
        for attempt in range(4):
            req = urllib.request.Request(url, data=data, method=method, headers={
                "Authorization": f"Bearer {self._jwt()}",
                "Content-Type": "application/json",
            })
            try:
                with urllib.request.urlopen(req, timeout=60) as resp:
                    raw = resp.read()
                    return json.loads(raw) if raw else {}
            except urllib.error.HTTPError as exc:
                err_body = exc.read().decode(errors="replace")
                if exc.code in (429, 500, 502, 503, 504) and attempt < 3:
                    time.sleep(2 ** attempt * 2)
                    continue
                raise AscError(exc.code, err_body) from None
            except (urllib.error.URLError, TimeoutError):
                # Apple's API is occasionally slow. Only retry reads: a POST that timed out may
                # still have created the object.
                if method == "GET" and attempt < 3:
                    time.sleep(2 ** attempt * 2)
                    continue
                raise
        raise RuntimeError("unreachable")

    def get_all(self, path: str, params: dict | None = None, paged: bool = True) -> tuple[list, list]:
        """Follow pagination; returns (data, included). Relationship paths reject `limit`."""
        params = dict(params or {})
        if paged:
            params.setdefault("limit", "200")
        data, included = [], []
        doc = self.request("GET", path, params)
        while True:
            data += doc.get("data", [])
            included += doc.get("included", [])
            nxt = doc.get("links", {}).get("next")
            if not nxt:
                return data, included
            doc = self.request("GET", nxt)

    # --- Provisioning helpers -------------------------------------------------

    def find_bundle_id(self, identifier: str) -> dict | None:
        data, _ = self.get_all("/v1/bundleIds", {"filter[identifier]": identifier})
        return next((b for b in data if b["attributes"]["identifier"] == identifier), None)

    def create_bundle_id(self, identifier: str, name: str) -> dict:
        body = {"data": {"type": "bundleIds", "attributes": {
            "identifier": identifier, "name": name, "platform": "IOS"}}}
        return self.request("POST", "/v1/bundleIds", body=body)["data"]

    def capabilities(self, bundle_id: str) -> set[str]:
        data, _ = self.get_all(f"/v1/bundleIds/{bundle_id}/bundleIdCapabilities", paged=False)
        return {c["attributes"]["capabilityType"] for c in data}

    def enable_capability(self, bundle_id: str, capability: str) -> None:
        body = {"data": {"type": "bundleIdCapabilities",
                         "attributes": {"capabilityType": capability},
                         "relationships": {"bundleId": {"data": {"type": "bundleIds", "id": bundle_id}}}}}
        self.request("POST", "/v1/bundleIdCapabilities", body=body)

    def profiles_for(self, bundle_id: str) -> list[dict]:
        """Ad Hoc profiles of one App ID, each with its certificate and device ids."""
        data, _ = self.get_all(f"/v1/bundleIds/{bundle_id}/profiles", paged=False)
        out = []
        for p in data:
            if p["attributes"].get("profileType") != "IOS_APP_ADHOC":
                continue
            certs, _ = self.get_all(f"/v1/profiles/{p['id']}/certificates", paged=False)
            devs, _ = self.get_all(f"/v1/profiles/{p['id']}/devices", paged=False)
            p["certificate_ids"] = {c["id"] for c in certs}
            p["device_ids"] = {d["id"] for d in devs}
            out.append(p)
        return out

    def get_profile(self, profile_id: str) -> dict:
        return self.request("GET", f"/v1/profiles/{profile_id}")["data"]

    def create_profile(self, name: str, bundle_id: str, cert_id: str, device_ids: list[str]) -> dict:
        body = {"data": {"type": "profiles",
                         "attributes": {"name": name, "profileType": "IOS_APP_ADHOC"},
                         "relationships": {
                             "bundleId": {"data": {"type": "bundleIds", "id": bundle_id}},
                             "certificates": {"data": [{"type": "certificates", "id": cert_id}]},
                             "devices": {"data": [{"type": "devices", "id": d} for d in device_ids]}}}}
        return self.request("POST", "/v1/profiles", body=body)["data"]

    def delete_profile(self, profile_id: str) -> None:
        self.request("DELETE", f"/v1/profiles/{profile_id}")

    def certificates(self) -> list[dict]:
        data, _ = self.get_all("/v1/certificates")
        return data

    def devices(self) -> list[dict]:
        data, _ = self.get_all("/v1/devices", {"filter[status]": "ENABLED"})
        return [d for d in data if d["attributes"].get("platform") in ("IOS", "UNIVERSAL")]
