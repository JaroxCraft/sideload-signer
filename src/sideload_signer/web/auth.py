"""Single-password login with a signed session cookie.

The service is meant for one owner behind a private network, so there are no user accounts. The
session key is derived from the password: changing the password logs out every session.
"""

from __future__ import annotations

import hashlib
import hmac
import secrets
import tempfile
import time
from pathlib import Path

from fastapi import HTTPException, Request, Response

from ..config import Settings

COOKIE = "session"
# How many times the password is scrambled. Many rounds make guessing a stolen hash slow.
PBKDF2_ITERATIONS = 600_000
NOT_LOGGED_IN = 401
FORBIDDEN = 403
SECONDS_PER_DAY = 86400


def hash_password(password: str, salt: str = "") -> str:
    """Scramble a password so it can be saved: ``<random salt>:<scrambled password>``, both in hex."""
    salt = salt or secrets.token_hex(16)
    digest = hashlib.pbkdf2_hmac("sha256", password.encode(), bytes.fromhex(salt), PBKDF2_ITERATIONS)
    return f"{salt}:{digest.hex()}"


def _session_key(folder: Path, secret: str) -> bytes:
    """Keep cookies valid across restarts, but isolate instances that share a password."""
    salt_file = folder / "session-salt"
    try:
        salt = salt_file.read_bytes()
    except FileNotFoundError:
        salt = secrets.token_bytes(32)
        salt_file.write_bytes(salt)
    return hashlib.pbkdf2_hmac("sha256", secret.encode(), salt, PBKDF2_ITERATIONS)


class Auth:
    """Checks the password and issues session cookies.

    A cookie is ``<expiry time>.<signature>``, so nothing needs to be stored on the server.

    Before any password is set, the instance is in setup mode: a one-time setup code is written to
    ``private/setup-code`` and works as the password until the owner chooses a real one.
    """

    def __init__(self, settings: Settings):
        self._password = settings.app_password  # set by an environment variable
        self._hash = "" if self._password else settings.password_hash  # set in the settings page
        self.setup = not (self._password or self._hash)
        setup_file = settings.private_dir / "setup-code"
        settings.private_dir.mkdir(mode=0o700, exist_ok=True)
        if self.setup:
            self._password = secrets.token_urlsafe(18)
            self._key = secrets.token_bytes(32)
            # Write the code to a temporary file first, so the setup file never holds half a code.
            with tempfile.NamedTemporaryFile(dir=settings.private_dir, delete=False) as file:
                file.write(self._password.encode() + b"\n")
            Path(file.name).replace(setup_file)
        else:
            setup_file.unlink(missing_ok=True)
            self._key = _session_key(settings.private_dir, self._password or self._hash)
        self.secure = settings.cookie_secure
        # Unless COOKIE_SECURE is set, the cookie is also marked secure whenever the page came over HTTPS.
        self.auto_secure = "COOKIE_SECURE" not in settings.locked
        self.max_age = settings.session_days * SECONDS_PER_DAY

    def set_cookie(self, response: Response, request: Request) -> None:
        """Log the browser in by giving it a new session cookie."""
        secure = self.secure or (self.auto_secure and request.url.scheme == "https")
        response.set_cookie(
            COOKIE, self.new_session(), max_age=self.max_age, httponly=True, secure=secure, samesite="lax"
        )

    def check_password(self, candidate: str) -> bool:
        """Compare in a way that takes equally long however many letters are right, so timing gives nothing away."""
        if self._hash:
            salt = self._hash.partition(":")[0]
            return hmac.compare_digest(hash_password(candidate, salt), self._hash)
        return bool(self._password) and hmac.compare_digest(candidate.encode(), self._password.encode())

    def _sign(self, value: str) -> str:
        """A tamper-proof stamp (an HMAC, using SHA-256): only someone who knows the key can make a matching one."""
        return hmac.new(self._key, value.encode(), hashlib.sha256).hexdigest()

    def new_session(self) -> str:
        """A new cookie value: when it expires, a dot, and the signature of that time."""
        expires = str(int(time.time()) + self.max_age)
        return f"{expires}.{self._sign(expires)}"

    def is_logged_in(self, request: Request) -> bool:
        # The cookie reads "<expiry time>.<signature>": it must not be expired and the signature must match.
        cookie = request.cookies.get(COOKIE, "")
        expires, _, signature = cookie.partition(".")
        not_expired = expires.isdigit() and int(expires) > time.time()
        return not_expired and hmac.compare_digest(signature, self._sign(expires))

    def require(self, request: Request) -> None:
        """For API calls: a valid session plus a custom header that cross-site forms cannot send."""
        if not self.is_logged_in(request):
            raise HTTPException(NOT_LOGGED_IN, "Not logged in")
        # Web pages on other sites cannot add this header to a request, so it shows the call came from our own pages.
        if request.method != "GET" and request.headers.get("x-requested-with") != "sideload-signer":
            raise HTTPException(FORBIDDEN, "Missing X-Requested-With header")
