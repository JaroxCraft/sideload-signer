"""Single-password login with a signed session cookie.

The service is meant for one owner behind a private network, so there are no user accounts. The
session key is derived from the password: changing the password logs out every session.
"""

from __future__ import annotations

import hashlib
import hmac
import time

from fastapi import HTTPException, Request

COOKIE = "session"


class Auth:
    def __init__(self, password: str, secure: bool, days: int):
        self._password = password
        self._key = hashlib.sha256(b"sideload-signer/session/" + password.encode()).digest()
        self.secure = secure
        self.max_age = days * 86400

    def check_password(self, candidate: str) -> bool:
        return hmac.compare_digest(candidate.encode(), self._password.encode())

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
