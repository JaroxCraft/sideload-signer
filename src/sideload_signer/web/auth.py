"""Single-password login with a signed session cookie.

The service is meant for one owner behind a private network, so there are no user accounts. The
session key is derived from the password: changing the password logs out every session.
"""

from __future__ import annotations

import hashlib
import hmac
import logging
import secrets
import time

from fastapi import HTTPException, Request, Response

from ..config import Settings

COOKIE = "session"


def hash_password(password: str, salt: str = "") -> str:
    salt = salt or secrets.token_hex(16)
    digest = hashlib.pbkdf2_hmac("sha256", password.encode(), bytes.fromhex(salt), 600_000)
    return f"{salt}:{digest.hex()}"


class Auth:
    def __init__(self, settings: Settings):
        self._password = settings.app_password
        self._hash = "" if self._password else settings.password_hash
        self.setup = not (self._password or self._hash)
        if self.setup:
            self._password = secrets.token_urlsafe(18)
            logging.getLogger(__name__).warning("Temporary setup password: %s", self._password)
        secret = self._password or self._hash
        self._key = hashlib.sha256(b"sideload-signer/session/" + secret.encode()).digest()
        self.secure = settings.cookie_secure
        self.auto_secure = "COOKIE_SECURE" not in settings.locked
        self.max_age = settings.session_days * 86400

    def set_cookie(self, response: Response, request: Request) -> None:
        secure = self.secure or (self.auto_secure and request.url.scheme == "https")
        response.set_cookie(
            COOKIE, self.new_session(), max_age=self.max_age, httponly=True, secure=secure, samesite="lax"
        )

    def check_password(self, candidate: str) -> bool:
        if self._hash:
            return hmac.compare_digest(hash_password(candidate, self._hash.partition(":")[0]), self._hash)
        return bool(self._password) and hmac.compare_digest(candidate.encode(), self._password.encode())

    def _sign(self, value: str) -> str:
        return hmac.new(self._key, value.encode(), hashlib.sha256).hexdigest()

    def new_session(self) -> str:
        expires = str(int(time.time()) + self.max_age)
        return f"{expires}.{self._sign(expires)}"

    def is_logged_in(self, request: Request) -> bool:
        raw = request.cookies.get(COOKIE, "")
        expires, _, signature = raw.partition(".")
        return expires.isdigit() and int(expires) > time.time() and hmac.compare_digest(signature, self._sign(expires))

    def require(self, request: Request) -> None:
        """For API calls: a valid session plus a custom header that cross-site forms cannot send."""
        if not self.is_logged_in(request):
            raise HTTPException(401, "Not logged in")
        if request.method != "GET" and request.headers.get("x-requested-with") != "sideload-signer":
            raise HTTPException(403, "Missing X-Requested-With header")
