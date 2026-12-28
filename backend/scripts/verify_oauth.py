#!/usr/bin/env python3
"""End-to-end check of Sign in with Google and Sign in with Apple.

Runs a fake OpenID provider (http.server.ThreadingHTTPServer) that plays
both Google (/google/{authorize,token,jwks}) and Apple
(/apple/{authorize,token,jwks}), with real RS256 id_tokens signed by RSA
keys generated here, and drives the API's sign-in flows against it the way
a browser would (start, provider, callback, session cookie).

Generate a throwaway Sign in with Apple key, then start the stack with the
provider endpoints pointed at the fake provider (the client ids below are
this script's defaults; it reads the same environment variables):

    python3 scripts/verify_oauth.py --write-apple-key /tmp/apple-oauth.p8
    export GOOGLE_CLIENT_ID=verify-oauth.apps.googleusercontent.com \\
        GOOGLE_CLIENT_SECRET=verify-oauth-google-secret \\
        APPLE_CLIENT_ID=com.example.internetofdogs.verify \\
        APPLE_TEAM_ID=VRFYTEAM01 APPLE_KEY_ID=VRFYKEY001
    APPLE_PRIVATE_KEY="$(base64 < /tmp/apple-oauth.p8 | tr -d '\\n')" \\
    GOOGLE_OIDC_BASE_URL=http://host.docker.internal:19090/google \\
    APPLE_OIDC_BASE_URL=http://host.docker.internal:19090/apple \\
    ADMIN_EMAILS=ci-oauth-admin@example.com \\
        docker compose up --build -d --wait
    python3 scripts/verify_oauth.py --base-url http://localhost:8080 \\
        --idp-host host.docker.internal --idp-port 19090 \\
        --apple-private-key-file /tmp/apple-oauth.p8 \\
        --admin-email ci-oauth-admin@example.com

Checks 11 (development sign-in) and 12 (demo login) adapt to what GET
/api/v1/auth/providers reports: as above, they verify that POST
/api/v1/auth/dev-session and POST /api/v1/auth/demo-login are 404; add
DEV_AUTH_ENABLED=true DEMO_MODE=true to the docker compose line to run
their signed-in half instead (CI runs both passes).

The API reaches the fake provider on the Docker host as host.docker.internal
(docker-compose.yml maps it to the host gateway, on Linux too); the port is
fixed (--idp-port) because the API needs the URL at startup. If the API's
PUBLIC_BASE_URL is not --base-url (say, API_PORT maps another host port),
pass it as --public-base-url.

1. Routes. GET /api/v1/auth/providers lists ["google", "apple"]; other
   methods are 405 with the right allow header; an unknown provider is 404;
   a return_to other than /app, /admin and mobile (https://evil.example,
   //evil.example, /other, /app/evil) is 400, and so is a malformed
   code_challenge, one without code_challenge_method=S256, or one without
   return_to=mobile. Every response is no-store.
   GET / redirects (302) to the web app at /app.
2. Google. /start redirects (302) to the provider with response_type=code,
   the client id, the exact redirect_uri, scope "openid email profile",
   256-bit state and nonce, an S256 PKCE challenge and
   prompt=select_account, and sets pt_oauth_tx (HttpOnly, SameSite=Lax,
   scoped to the callback path, 10 minutes) to SHA-256(state). The token
   endpoint gets the client secret and a code_verifier matching the
   challenge. The callback sets an HttpOnly pt_session cookie, clears
   pt_oauth_tx and redirects (302) to /app, the default return_to; GET
   /api/v1/auth/me shows the new owner (role owner, the Google profile
   name). Signing in again reaches the same owner, and return_to=/, which
   pages loaded before the dashboard moved to /app still send, ends at /app
   too.
3. No password sign-in. POST (and GET) /api/v1/auth/register and
   /api/v1/auth/login are 404 {"error": "Not found"} for that Google-only
   account and for a fresh email: no session is set and no account is
   created.
4. Verified-email linking. An Apple form_post callback (303) with the same
   email (in another case, email_verified "true" as a string) signs in to
   the same owner: no duplicate account. The Apple token request carries a
   fresh ES256 client_secret whose signature (the --apple-private-key-file
   key) and claims (iss team id, sub client id, aud issuer, 5-minute
   lifetime) are checked. A second Apple identity for the same email is
   refused with auth_error=account_conflict.
5. Apple Private Relay. A new account with a @privaterelay.appleid.com email
   and the first-login user JSON ("Lucía" "Gómez") is named "Lucía Gómez";
   signing in again without user keeps the name and the owner. A relay
   account without user is named "Pet Owner".
6. Unverified email (email_verified false or "false"): redirected with
   auth_error=unverified_email and no pt_session, whether the email
   belongs to an existing owner (no takeover) or not (no account is
   created, checked through the admin API).
7. Replay, CSRF and tampering: a used state is auth_error=invalid_state
   (Google and Apple); a Google callback without pt_oauth_tx, or with the
   cookie of another sign-in, is invalid_state (and the real browser can
   still finish); a Google state used on the Apple callback is
   invalid_state; a wrong nonce, a tampered signature, a wrong audience or
   an expired id_token is auth_error=provider_error; a cancelled sign-in
   is auth_error=cancelled and keeps return_to.
8. Key rotation. The provider switches to a second RSA key (new kid) and
   drops the first: the API refreshes the JWK Set once on the unknown kid
   and the sign-in succeeds (Google and Apple). Tokens naming a kid the
   provider never published fail, and repeated ones cause no extra JWK Set
   request (the forced refresh is rate-limited).
9. ADMIN_EMAILS bootstrap. Signing in with --admin-email (listed in
   ADMIN_EMAILS) and return_to=/admin redirects to /admin with an admin
   account (GET /api/v1/admin/overview is 200); another email gets an
   owner. (Runs right after 1: later checks look accounts up as this
   admin.)
10. Linked identities in the admin member detail. GET
   /api/v1/admin/owners/:id lists exactly the identities of a Google-only
   owner, an Apple-only Private Relay owner and the Google + Apple owner
   linked by verified email (oldest first: provider, email, email_verified,
   created_at), and never the provider subject.
11. Development sign-in. POST /api/v1/auth/dev-session answers 405 (allow:
   POST) to other methods. Without DEV_AUTH_ENABLED it is 404 Not found
   (no-store) for every request, before the body or the Origin is looked
   at: no session, no account. With DEV_AUTH_ENABLED=true: a cross-origin
   Origin is 403 and invalid bodies are 415/400, all before any account
   exists; a new email (sent padded and uppercase, with "role": "admin")
   creates a passwordless owner with role owner, named after the email's
   local part (cut to 60 characters), with no linked identity, and answers
   200 with the owner, a session token and an HttpOnly pt_session cookie
   that /api/v1/auth/me accepts; signing in again (another display name,
   a role, a same-origin Origin) returns the same, untouched owner with a
   new session, both sessions staying valid; an existing Google + Apple
   owner and the ADMIN_EMAILS admin keep their name, role and identities.
12. Demo login. POST /api/v1/auth/demo-login answers 405 (allow: POST) to
   other methods. Without DEMO_MODE it is 404 for every email, with no
   session. With DEMO_MODE=true: a cross-origin Origin is 403; any email
   but @demo.local (the OAuth owners, the admin) is 403; an unknown
   @demo.local email is 404 and creates no account; a passwordless
   @demo.local account created through Google sign-in (which has no
   password sign-in either: /api/v1/auth/login is 404), one created
   through POST /api/v1/auth/dev-session when DEV_AUTH_ENABLED is on, and a
   seeded demo account if any (scripts/simulate_community.py) sign in with
   200, a session token and an HttpOnly pt_session cookie that
   /api/v1/auth/me accepts, the email being normalised first.
13. Sign-in UI contract, from the live server: /app and /admin carry the
   strict Content-Security-Policy, the Google / Apple button containers
   and no password field, login or registration form, inline script or
   inline event handler; the frontend modules use no HTML sink
   (innerHTML, outerHTML, insertAdjacentHTML, document.write) and never
   reference the demo password or the password login and registration
   routes; the sign-in links the UI builds (return_to /app and /admin) are
   accepted by /start.
14. Mobile handoff (return_to=mobile), with the app's own PKCE: /start gets
   an S256 code_challenge, which never reaches the provider. The Google
   callback (302) and the Apple callback (303) redirect to
   internetofdogs://auth/callback?code= with a single-use ptm_ code and set
   no pt_session cookie (pt_oauth_tx is still required and cleared). POST
   /api/v1/auth/oauth/mobile-exchange trades the code and its code_verifier
   for {"owner", "session_token"} (no cookie, no-store), accepted as a
   Bearer token by /api/v1/auth/me; the same identity signed in on the web
   reaches the same owner. The code without its verifier, or with another
   one, is 401 and stays valid for the app that has it. A sign-in started
   without a challenge (an older app) needs no verifier and refuses one.
   Replaying a code, a well-formed unknown code, a malformed code and a
   session token used as a code are 401; the code itself is no Bearer token.
   A cancelled, unverified-email or replayed mobile sign-in redirects to
   internetofdogs://auth/callback?auth_error=<code> without a code, and
   creates no account (a mobile state is marked "mobile.", so even a callback
   whose sign-in is gone reports to the app). The exchange answers 405
   (allow: POST), 415 and 400 like the other JSON endpoints.

Forced JWK Set refreshes are rate-limited (one per provider per 10 s), so
leave about 10 s between runs against the same API. Every other account is
fresh per run. Uses only the Python 3 standard library (3.9+) and the
sibling verify_deliveries.py (P-256 arithmetic). Exits 0 when every check
passes and 1 on the first failure.
"""

import argparse
import base64
import hashlib
import http.client
import json
import math
import os
import re
import secrets
import sys
import threading
import time
import urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from verify_deliveries import (  # noqa: E402
    P256_G,
    P256_N,
    CheckFailed,
    b64url_decode,
    b64url_encode,
    check,
    es256_verify,
    p256_encode,
    p256_multiply,
)

DEFAULT_GOOGLE_CLIENT_ID = "verify-oauth.apps.googleusercontent.com"
DEFAULT_GOOGLE_CLIENT_SECRET = "verify-oauth-google-secret"
DEFAULT_APPLE_CLIENT_ID = "com.example.internetofdogs.verify"
DEFAULT_APPLE_TEAM_ID = "VRFYTEAM01"
DEFAULT_APPLE_KEY_ID = "VRFYKEY001"
DEFAULT_ADMIN_EMAIL = "ci-oauth-admin@example.com"
DEMO_EMAIL_SUFFIX = "@demo.local"
DEMO_LOGIN = "/api/v1/auth/demo-login"
DEV_SESSION = "/api/v1/auth/dev-session"
# The password routes PR 3 removed: unknown paths now, for every method.
RETIRED_PASSWORD_ROUTES = ["/api/v1/auth/register", "/api/v1/auth/login"]
OWNER_KEYS = {"id", "email", "display_name", "community_handle", "role", "created_at"}
IDENTITY_KEYS = {"provider", "email", "email_verified", "created_at"}
RFC3339_UTC = re.compile(r"\A(\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2})(?:\.(\d{1,9}))?Z\Z")
# The Content-Security-Policy of index.html and admin.html.
STRICT_CSP = (
    "default-src 'self'; script-src 'self' https://unpkg.com; style-src 'self' https://unpkg.com; "
    "img-src 'self' data: https://unpkg.com https://tile.openstreetmap.org; connect-src 'self' ws: wss:; "
    "manifest-src 'self'; object-src 'none'; base-uri 'none'; form-action 'none'"
)
# Every frontend module under /static.
STATIC_MODULES = [
    "app.js",
    "auth.js",
    "api.js",
    "dom.js",
    "admin.js",
    "admin-api.js",
    "community.js",
    "format.js",
    "history.js",
    "nearby.js",
    "notify.js",
    "pet-status.js",
    "pets-view.js",
    "polygon.js",
    "zone-editor.js",
]
HTML_SINKS = ["innerHTML", "outerHTML", "insertAdjacentHTML", "document.write"]

CALLBACK = {
    "google": "/api/v1/auth/oauth/google/callback",
    "apple": "/api/v1/auth/oauth/apple/callback",
}
TX_TTL_S = 600
CLIENT_SECRET_TTL_S = 300
REFRESH_INTERVAL_S = 10
MOBILE_EXCHANGE = "/api/v1/auth/oauth/mobile-exchange"
MOBILE_CALLBACK = "internetofdogs://auth/callback"
MOBILE_INVALID_CODE = "Invalid or expired sign-in code"
INVALID_CHALLENGE = "code_challenge must be 43 base64url characters, with code_challenge_method=S256"
CHALLENGE_NOT_MOBILE = "code_challenge is only for return_to=mobile"
MOBILE_CODE = re.compile(r"\Aptm_[0-9a-f]{64}\Z")
TOKEN_CHARS = re.compile(r"\A[A-Za-z0-9_-]{43}\Z")
HEX64 = re.compile(r"\A[0-9a-f]{64}\Z")
SESSION_TOKEN = re.compile(r"\Apts_[0-9a-f]{64}\Z")


def log(message):
    print(message, flush=True)


def step(message):
    log(f"==> {message}")


def ok(message):
    log(f"    ok  {message}")


def sha256_hex(text):
    return hashlib.sha256(text.encode()).hexdigest()


def s256(verifier):
    return b64url_encode(hashlib.sha256(verifier.encode()).digest())


def jwt_parts(token):
    header, claims, signature = token.split(".")
    return (
        json.loads(b64url_decode(header)),
        json.loads(b64url_decode(claims)),
        (header + "." + claims).encode(),
        b64url_decode(signature),
    )


# RSA (RS256): key generation and PKCS #1 v1.5 signatures ------------------------------
# Plain Python integers: a second or so per key, which is plenty here.

SMALL_PRIMES = [n for n in range(3, 2000, 2) if all(n % d for d in range(3, int(n**0.5) + 1, 2))]
SHA256_DIGEST_INFO = bytes.fromhex("3031300d060960864801650304020105000420")


def probable_prime(n, rounds=24):
    for p in SMALL_PRIMES:
        if n % p == 0:
            return n == p
    d, r = n - 1, 0
    while d % 2 == 0:
        d //= 2
        r += 1
    for _ in range(rounds):
        x = pow(secrets.randbelow(n - 3) + 2, d, n)
        if x in (1, n - 1):
            continue
        for _ in range(r - 1):
            x = pow(x, 2, n)
            if x == n - 1:
                break
        else:
            return False
    return True


def random_prime(bits):
    while True:
        # The two top bits set, so a product of two has exactly 2 * bits bits.
        candidate = secrets.randbits(bits) | (3 << (bits - 2)) | 1
        if probable_prime(candidate):
            return candidate


class RsaKey:
    """An RSA-2048 signing key of the fake provider, published as a JWK."""

    def __init__(self, kid):
        self.kid = kid
        self.e = 65537
        while True:
            p, q = random_prime(1024), random_prime(1024)
            phi = (p - 1) * (q - 1)
            if p != q and math.gcd(self.e, phi) == 1:
                break
        self.n = p * q
        self.d = pow(self.e, -1, phi)
        self.size = (self.n.bit_length() + 7) // 8
        probe = self.sign(b"self-test")
        assert pow(int.from_bytes(probe, "big"), self.e, self.n).to_bytes(self.size, "big").endswith(
            hashlib.sha256(b"self-test").digest()
        )

    def jwk(self):
        return {
            "kty": "RSA",
            "use": "sig",
            "alg": "RS256",
            "kid": self.kid,
            "n": b64url_encode(self.n.to_bytes(self.size, "big")),
            "e": b64url_encode(self.e.to_bytes(3, "big")),
        }

    def sign(self, message):
        digest_info = SHA256_DIGEST_INFO + hashlib.sha256(message).digest()
        padded = b"\x00\x01" + b"\xff" * (self.size - len(digest_info) - 3) + b"\x00" + digest_info
        return pow(int.from_bytes(padded, "big"), self.d, self.n).to_bytes(self.size, "big")


def rs256_jwt(claims, key, kid=None):
    header = {"alg": "RS256", "kid": kid or key.kid, "typ": "JWT"}
    signing_input = b64url_encode(json.dumps(header).encode()) + "." + b64url_encode(json.dumps(claims).encode())
    return signing_input + "." + b64url_encode(key.sign(signing_input.encode()))


# P-256 keys in PEM (Sign in with Apple .p8) ---------------------------------------------

OID_EC_PUBLIC_KEY = bytes.fromhex("06072a8648ce3d0201")
OID_PRIME256V1 = bytes.fromhex("06082a8648ce3d030107")


def der(tag, content):
    length = len(content)
    if length < 0x80:
        encoded = bytes([length])
    else:
        raw = length.to_bytes((length.bit_length() + 7) // 8, "big")
        encoded = bytes([0x80 | len(raw)]) + raw
    return bytes([tag]) + encoded + content


def der_items(data):
    """The (tag, content) items of a DER sequence's content."""
    items, index = [], 0
    while index < len(data):
        tag, length = data[index], data[index + 1]
        index += 2
        if length & 0x80:
            count = length & 0x7F
            length = int.from_bytes(data[index:index + count], "big")
            index += count
        items.append((tag, data[index:index + length]))
        index += length
    return items


def p256_private_key_pem(scalar):
    """A PKCS #8 PEM like Apple's .p8 files: an ECPrivateKey (RFC 5915) with
    the public key, inside a PrivateKeyInfo naming the P-256 curve."""
    public = p256_encode(p256_multiply(scalar, P256_G))
    ec_private_key = der(
        0x30,
        der(0x02, b"\x01") + der(0x04, scalar.to_bytes(32, "big")) + der(0xA1, der(0x03, b"\x00" + public)),
    )
    algorithm = der(0x30, OID_EC_PUBLIC_KEY + OID_PRIME256V1)
    info = der(0x30, der(0x02, b"\x00") + algorithm + der(0x04, ec_private_key))
    body = base64.b64encode(info).decode()
    lines = [body[i:i + 64] for i in range(0, len(body), 64)]
    return "-----BEGIN PRIVATE KEY-----\n" + "\n".join(lines) + "\n-----END PRIVATE KEY-----\n"


def p256_scalar_from_pem(text):
    """The private scalar of a P-256 PKCS #8 or SEC1 PEM (also accepted:
    literal \\n escapes, or the PEM base64-encoded, like APPLE_PRIVATE_KEY)."""
    text = text.strip()
    if not text.startswith("-----BEGIN"):
        text = base64.b64decode("".join(text.split())).decode().strip()
    text = text.replace("\\r\\n", "\n").replace("\\n", "\n")
    body = "".join(line for line in text.splitlines() if line and not line.startswith("-----"))
    (tag, content), = der_items(base64.b64decode(body))
    items = der_items(content)
    if items[0] == (0x02, b"\x00"):  # PKCS #8: the ECPrivateKey is in an OCTET STRING.
        check(OID_PRIME256V1 in items[1][1], "the Apple key is not a P-256 key")
        (tag, content), = der_items(items[2][1])
        items = der_items(content)
    check(items[0] == (0x02, b"\x01") and items[1][0] == 0x04, "unrecognised EC private key")
    return int.from_bytes(items[1][1], "big")


# The fake OpenID provider -------------------------------------------------------------


class Identity:
    """Who signs in at the fake provider next, and how the id_token is made.

    `claims` override or add id_token claims (None removes one); `kid`
    names another key id in the header; `tamper` corrupts the signature;
    `error` makes the provider answer the authorization with that error
    instead of a code."""

    def __init__(self, sub, email, email_verified, claims=None, kid=None, tamper=False, error=None):
        self.sub = sub
        self.email = email
        self.email_verified = email_verified
        self.claims = claims or {}
        self.kid = kid
        self.tamper = tamper
        self.error = error


class Provider:
    """The state of one fake provider (google or apple)."""

    def __init__(self, name, issuer, client_id, key):
        self.name = name
        self.issuer = issuer
        self.client_id = client_id
        self.signing_key = key
        self.published = [key]
        self.queue = []
        self.jwks_requests = 0
        # Token requests that passed every check, and why others failed.
        self.token_grants = []
        self.token_failures = []


class FakeIdp:
    def __init__(self, bind, port, host, args, apple_public_point, first_key):
        origin = f"http://{host}:{port}"
        self.local_origin = f"http://127.0.0.1:{port}"
        self.origin = origin
        self.google_secret = args.google_client_secret
        self.apple_team_id = args.apple_team_id
        self.apple_key_id = args.apple_key_id
        self.apple_public_point = apple_public_point
        self.providers = {
            "google": Provider("google", origin + "/google", args.google_client_id, first_key),
            "apple": Provider("apple", origin + "/apple", args.apple_client_id, first_key),
        }
        self.codes = {}
        self.lock = threading.Lock()
        idp = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *_args):
                pass

            def do_GET(self):
                idp.handle(self, "GET")

            def do_POST(self):
                idp.handle(self, "POST")

        ThreadingHTTPServer.request_queue_size = 64
        self.server = ThreadingHTTPServer((bind, port), Handler)
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)

    def start(self):
        self.thread.start()

    def stop(self):
        self.server.shutdown()
        self.server.server_close()

    def enqueue(self, provider, identity):
        with self.lock:
            self.providers[provider].queue.append(identity)

    def rotate(self, provider, key):
        with self.lock:
            self.providers[provider].signing_key = key
            self.providers[provider].published = [key]

    # Requests ----------------------------------------------------------------

    def handle(self, request, method):
        path, _, query = request.path.partition("?")
        parts = path.strip("/").split("/")
        if len(parts) != 2 or parts[0] not in self.providers:
            return self.reply(request, 404, {"error": "not_found"})
        provider, endpoint = self.providers[parts[0]], parts[1]
        try:
            if method == "GET" and endpoint == "jwks":
                with self.lock:
                    provider.jwks_requests += 1
                    keys = [key.jwk() for key in provider.published]
                return self.reply(request, 200, {"keys": keys}, [("Cache-Control", "public, max-age=3600")])
            if method == "GET" and endpoint == "authorize":
                return self.authorize(request, provider, dict(urllib.parse.parse_qsl(query, keep_blank_values=True)))
            if method == "POST" and endpoint == "token":
                length = int(request.headers.get("Content-Length") or 0)
                body = request.rfile.read(length).decode()
                return self.token(request, provider, request.headers.get("Content-Type", ""), body)
        except Exception as error:  # noqa: BLE001 - report, never hang the API
            with self.lock:
                provider.token_failures.append(f"{endpoint}: {error!r}")
            return self.reply(request, 500, {"error": "server_error"})
        return self.reply(request, 404, {"error": "not_found"})

    def authorize(self, request, provider, params):
        """The user signs in at the provider: a code bound to the request's
        client, redirect URI, PKCE challenge and nonce."""
        with self.lock:
            identity = provider.queue.pop(0) if provider.queue else None
        if identity is None:
            return self.reply(request, 400, {"error": "no identity queued"})
        redirect_uri, state = params.get("redirect_uri", ""), params.get("state", "")
        if identity.error:
            result = {"error": identity.error, "state": state}
        else:
            code = secrets.token_urlsafe(24)
            with self.lock:
                self.codes[code] = {
                    "provider": provider.name,
                    "client_id": params.get("client_id"),
                    "redirect_uri": redirect_uri,
                    "challenge": params.get("code_challenge"),
                    "nonce": params.get("nonce"),
                    "identity": identity,
                }
            result = {"code": code, "state": state}
        if provider.name == "google":
            location = redirect_uri + "?" + urllib.parse.urlencode(result)
            return self.reply(request, 302, None, [("Location", location)])
        # Apple answers with a page that auto-posts these fields to the
        # redirect_uri (response_mode=form_post); the script posts them.
        return self.reply(request, 200, {"redirect_uri": redirect_uri, "form": result})

    def token(self, request, provider, content_type, body):
        fields = dict(urllib.parse.parse_qsl(body, keep_blank_values=True))
        problems = []
        if not content_type.startswith("application/x-www-form-urlencoded"):
            problems.append(f"content-type {content_type!r}")
        with self.lock:
            grant = self.codes.pop(fields.get("code", ""), None)
        if grant is None:
            problems.append("unknown or reused code")
        else:
            if grant["provider"] != provider.name:
                problems.append("code of another provider")
            if fields.get("grant_type") != "authorization_code":
                problems.append(f"grant_type {fields.get('grant_type')!r}")
            if fields.get("client_id") != provider.client_id or grant["client_id"] != provider.client_id:
                problems.append("client_id mismatch")
            if fields.get("redirect_uri") != grant["redirect_uri"]:
                problems.append("redirect_uri differs from the authorization request")
            if s256(fields.get("code_verifier", "")) != grant["challenge"]:
                problems.append("code_verifier does not match the S256 challenge")
        problems += self.client_authentication(provider, fields.get("client_secret", ""))
        if problems:
            with self.lock:
                provider.token_failures.append("; ".join(problems))
            return self.reply(request, 400, {"error": "invalid_grant", "error_description": "; ".join(problems)})
        id_token = self.id_token(provider, grant)
        with self.lock:
            provider.token_grants.append(grant["identity"].sub)
        return self.reply(
            request,
            200,
            {"access_token": secrets.token_urlsafe(16), "token_type": "Bearer", "expires_in": 3600, "id_token": id_token},
        )

    def client_authentication(self, provider, client_secret):
        if provider.name == "google":
            return [] if client_secret == self.google_secret else ["wrong Google client_secret"]
        # Apple: an ES256 JWT signed with the Sign in with Apple key.
        try:
            header, claims, signing_input, signature = jwt_parts(client_secret)
        except (ValueError, TypeError) as error:
            return [f"client_secret is not a JWT: {error}"]
        problems = []
        if header != {"alg": "ES256", "kid": self.apple_key_id}:
            problems.append(f"client_secret header {header}")
        if not es256_verify(signing_input, signature, self.apple_public_point):
            problems.append("client_secret signature does not verify with the Apple key")
        now = int(time.time())
        expected = {"iss": self.apple_team_id, "sub": provider.client_id, "aud": provider.issuer}
        for name, value in expected.items():
            if claims.get(name) != value:
                problems.append(f"client_secret {name} {claims.get(name)!r}, expected {value!r}")
        iat, exp = claims.get("iat"), claims.get("exp")
        if not isinstance(iat, int) or abs(iat - now) > 60:
            problems.append(f"client_secret iat {iat!r} is not now")
        elif exp != iat + CLIENT_SECRET_TTL_S:
            problems.append(f"client_secret exp {exp!r} is not iat + {CLIENT_SECRET_TTL_S}")
        return problems

    def id_token(self, provider, grant):
        identity = grant["identity"]
        now = int(time.time())
        claims = {
            "iss": provider.issuer,
            "aud": provider.client_id,
            "sub": identity.sub,
            "iat": now,
            "exp": now + 3600,
            "nonce": grant["nonce"],
            "email": identity.email,
            "email_verified": identity.email_verified,
        }
        if provider.name == "google":
            claims["azp"] = provider.client_id
        else:
            claims["nonce_supported"] = True
            if identity.email and identity.email.endswith("@privaterelay.appleid.com"):
                claims["is_private_email"] = "true"
        for name, value in identity.claims.items():
            if value is None:
                claims.pop(name, None)
            else:
                claims[name] = value
        token = rs256_jwt(claims, provider.signing_key, identity.kid)
        if identity.tamper:
            head, payload, signature = token.split(".")
            raw = bytearray(b64url_decode(signature))
            raw[-1] ^= 0x01
            token = ".".join([head, payload, b64url_encode(bytes(raw))])
        return token

    @staticmethod
    def reply(request, status, payload, headers=()):
        body = b"" if payload is None else json.dumps(payload).encode()
        request.send_response(status)
        for name, value in headers:
            request.send_header(name, value)
        if payload is not None:
            request.send_header("Content-Type", "application/json")
        request.send_header("Content-Length", str(len(body)))
        request.send_header("Connection", "close")
        request.end_headers()
        request.wfile.write(body)


# HTTP to the API (no redirects followed, raw Set-Cookie) ---------------------------------


class Response:
    def __init__(self, status, headers, body):
        self.status = status
        self.headers = headers
        self.body = body

    def header(self, name):
        values = self.all(name)
        return values[0] if values else None

    def all(self, name):
        return [value for key, value in self.headers if key.lower() == name.lower()]

    def json(self):
        return json.loads(self.body)

    def cookies(self):
        """name -> the whole Set-Cookie value."""
        return {value.split("=", 1)[0]: value for value in self.all("Set-Cookie")}

    def session_token(self):
        cookie = self.cookies().get("pt_session")
        if not cookie:
            return None
        return cookie.split(";", 1)[0].split("=", 1)[1]


def http_request(origin, method, path, headers=None, body=None):
    parts = urllib.parse.urlsplit(origin)
    connection = http.client.HTTPConnection(parts.hostname, parts.port or 80, timeout=30)
    try:
        connection.request(method, path, body=body, headers=dict(headers or {}))
        response = connection.getresponse()
        return Response(response.status, response.getheaders(), response.read())
    finally:
        connection.close()


# Sign-in flows --------------------------------------------------------------------------


class Run:
    def __init__(self, args, idp):
        self.args = args
        self.idp = idp
        self.base_url = args.base_url.rstrip("/")
        self.public_base_url = (args.public_base_url or args.base_url).rstrip("/")
        self.run_id = secrets.token_hex(4)
        # When each provider may last have forced a JWK Set refresh.
        self.first_sign_in = {}

    def api(self, method, path, headers=None, body=None):
        return http_request(self.base_url, method, path, headers, body)

    def start(self, provider, return_to=None, code_challenge=None):
        """GET /start: the authorization request and the pt_oauth_tx cookie.
        code_challenge is the mobile app's own PKCE challenge."""
        path = f"/api/v1/auth/oauth/{provider}/start"
        if return_to is not None:
            path += "?return_to=" + urllib.parse.quote(return_to, safe="")
        if code_challenge is not None:
            path += f"&code_challenge={code_challenge}&code_challenge_method=S256"
        response = self.api("GET", path)
        check(response.status == 302, f"GET {path}: expected 302, got {response.status} {response.body[:200]!r}")
        check(response.header("Cache-Control") == "no-store", f"GET {path}: the redirect must be no-store")
        location = response.header("Location")
        issuer = self.idp.providers[provider].issuer
        check(location.startswith(issuer + "/authorize?"), f"{provider} start redirected to {location}")
        params = dict(urllib.parse.parse_qsl(urllib.parse.urlsplit(location).query))
        cookie = response.cookies().get("pt_oauth_tx")
        return {"provider": provider, "location": location, "params": params, "cookie": cookie}

    def authorize(self, started, identity):
        """The browser at the provider: returns the callback request."""
        self.idp.enqueue(started["provider"], identity)
        local = started["location"].replace(self.idp.origin, self.idp.local_origin, 1)
        parts = urllib.parse.urlsplit(local)
        response = http_request(self.idp.local_origin, "GET", parts.path + "?" + parts.query)
        if started["provider"] == "google":
            check(response.status == 302, f"fake Google authorize: {response.status} {response.body!r}")
            return response.header("Location")
        check(response.status == 200, f"fake Apple authorize: {response.status} {response.body!r}")
        return response.json()

    def callback(self, provider, returned, cookie="auto", user=None, started=None):
        """Deliver the provider's answer to the API's callback, with the
        sign-in's pt_oauth_tx cookie (cookie="auto"), another one, or none."""
        if cookie == "auto":
            cookie = cookie_pair(started["cookie"]) if started and started["cookie"] else None
        headers = {"Cookie": cookie} if cookie else {}
        if provider == "google":
            parts = urllib.parse.urlsplit(returned)
            check(
                returned.startswith(self.public_base_url + CALLBACK["google"] + "?"),
                f"Google returned to {returned}, not the redirect_uri",
            )
            return self.api("GET", parts.path + "?" + parts.query, headers)
        check(returned["redirect_uri"] == self.public_base_url + CALLBACK["apple"], f"Apple redirect_uri {returned}")
        form = dict(returned["form"])
        if user is not None:
            form["user"] = user
        headers["Content-Type"] = "application/x-www-form-urlencoded"
        # Apple's form_post is a cross-site POST: the Origin is Apple's.
        headers["Origin"] = "https://appleid.apple.com"
        return self.api("POST", CALLBACK["apple"], headers, urllib.parse.urlencode(form))

    def sign_in(self, provider, identity, return_to=None, user=None, code_challenge=None):
        started = self.start(provider, return_to, code_challenge)
        returned = self.authorize(started, identity)
        response = self.callback(provider, returned, user=user, started=started)
        self.first_sign_in.setdefault(provider, time.monotonic())
        return response, started, returned

    def expect_signed_in(self, label, response, provider, return_to="/app"):
        status = 302 if provider == "google" else 303
        check(
            response.status == status and response.header("Location") == return_to,
            f"{label}: expected {status} to {return_to}, got {response.status} to {response.header('Location')} "
            f"(failures at the provider: {self.idp.providers[provider].token_failures})",
        )
        check(response.header("Cache-Control") == "no-store", f"{label}: the callback must be no-store")
        token = response.session_token()
        check(token is not None and SESSION_TOKEN.match(token), f"{label}: no pt_session cookie set")
        cookie = response.cookies()["pt_session"]
        for attribute in ("HttpOnly", "SameSite=Lax", "Path=/", "Max-Age=604800"):
            check(attribute in cookie.split("; "), f"{label}: pt_session cookie lacks {attribute}: {cookie}")
        return token

    def expect_auth_error(self, label, response, provider, code, return_to="/app"):
        status = 302 if provider == "google" else 303
        expected = f"{return_to}?auth_error={code}"
        check(
            response.status == status and response.header("Location") == expected,
            f"{label}: expected {status} to {expected}, got {response.status} to {response.header('Location')}",
        )
        check(response.session_token() is None, f"{label}: a failed sign-in must not set pt_session")
        check(response.header("Cache-Control") == "no-store", f"{label}: the callback must be no-store")

    def me(self, token):
        response = self.api("GET", "/api/v1/auth/me", {"Authorization": "Bearer " + token})
        check(response.status == 200, f"GET /api/v1/auth/me: expected 200, got {response.status}")
        return response.json()["owner"]

    def email(self, label):
        return f"oauth-{label}-{self.run_id}@example.com"

    def sub(self, label):
        return f"{label}-{self.run_id}-{secrets.token_hex(6)}"


def cookie_pair(set_cookie):
    return set_cookie.split(";", 1)[0]


# Scenarios ----------------------------------------------------------------------------


def check_routes(run):
    step("1. Routes, provider list, 404 and 405, return_to allowlist")
    response = run.api("GET", "/api/v1/auth/providers")
    check(response.status == 200, f"GET /api/v1/auth/providers: {response.status}")
    payload = response.json()
    check(payload.get("providers") == ["google", "apple"], f"providers: {payload}")
    check(set(payload) == {"providers", "demo_mode", "dev_auth_enabled"}, f"providers payload: {payload}")
    check(
        isinstance(payload["demo_mode"], bool) and isinstance(payload["dev_auth_enabled"], bool),
        f"demo_mode and dev_auth_enabled must be booleans: {payload}",
    )
    # Checks 11 and 12 run the half that matches the API's configuration.
    run.demo_mode = payload["demo_mode"]
    run.dev_auth_enabled = payload["dev_auth_enabled"]
    check(response.header("Cache-Control") == "no-store", "GET /api/v1/auth/providers must be no-store")
    ok(f"GET /api/v1/auth/providers -> {json.dumps(payload)}")

    for method, path, allow in [
        ("POST", "/api/v1/auth/providers", "GET"),
        ("POST", "/api/v1/auth/oauth/google/start", "GET"),
        ("POST", CALLBACK["google"], "GET"),
        ("GET", CALLBACK["apple"], "POST"),
        ("DELETE", CALLBACK["apple"], "POST"),
    ]:
        response = run.api(method, path)
        check(
            response.status == 405 and response.header("Allow") == allow
            and response.header("Cache-Control") == "no-store",
            f"{method} {path}: expected 405 allow {allow} no-store, got {response.status} {response.headers}",
        )
    ok("other methods are 405 with the right allow header, no-store")

    response = run.api("GET", "/api/v1/auth/oauth/github/start")
    check(
        response.status == 404 and response.json() == {"error": "OAuth provider is not configured"},
        f"unknown provider: {response.status} {response.body!r}",
    )
    ok("an unknown provider is 404")

    for return_to in [
        "https://evil.example",
        "//evil.example",
        "//app",
        "/other",
        "/app/",
        "/app/evil",
        "/app?x=1",
        "/admin/../x",
        "MOBILE",
        "internetofdogs://auth/callback",
    ]:
        path = "/api/v1/auth/oauth/google/start?return_to=" + urllib.parse.quote(return_to, safe="")
        response = run.api("GET", path)
        check(
            response.status == 400 and response.json() == {"error": "return_to must be /app, /admin or mobile"},
            f"return_to={return_to}: expected 400, got {response.status} {response.body!r}",
        )
        check(response.header("Location") is None and not response.all("Set-Cookie"), f"return_to={return_to}")
    ok("return_to=https://evil.example, //evil.example, /other, /app/evil ... -> 400, no redirect")

    challenge = s256(secrets.token_urlsafe(32))
    for params, message in [
        ({"return_to": "mobile", "code_challenge": challenge[:-1], "code_challenge_method": "S256"}, INVALID_CHALLENGE),
        ({"return_to": "mobile", "code_challenge": challenge + "=", "code_challenge_method": "S256"}, INVALID_CHALLENGE),
        ({"return_to": "mobile", "code_challenge": "", "code_challenge_method": "S256"}, INVALID_CHALLENGE),
        ({"return_to": "mobile", "code_challenge": challenge, "code_challenge_method": "plain"}, INVALID_CHALLENGE),
        ({"return_to": "mobile", "code_challenge": challenge}, INVALID_CHALLENGE),
        ({"return_to": "mobile", "code_challenge_method": "S256"}, INVALID_CHALLENGE),
        ({"return_to": "/app", "code_challenge": challenge, "code_challenge_method": "S256"}, CHALLENGE_NOT_MOBILE),
        ({"code_challenge": challenge, "code_challenge_method": "S256"}, CHALLENGE_NOT_MOBILE),
    ]:
        response = run.api("GET", "/api/v1/auth/oauth/google/start?" + urllib.parse.urlencode(params))
        check(
            response.status == 400 and response.json() == {"error": message},
            f"{params}: expected 400 {message!r}, got {response.status} {response.body!r}",
        )
        check(response.header("Location") is None and not response.all("Set-Cookie"), f"{params}: must not start a sign-in")
    ok("a malformed code_challenge, a method other than S256, or either without return_to=mobile -> 400")

    response = run.api("GET", "/")
    check(
        response.status == 302 and response.header("Location") == "/app" and not response.body,
        f"GET /: expected 302 to /app, got {response.status} to {response.header('Location')}",
    )
    ok("GET / -> 302 to /app")


def check_google(run):
    step("2. Google: PKCE + state + nonce, new account, session cookie")
    started = run.start("google")
    params = started["params"]
    expected = {
        "response_type": "code",
        "client_id": run.args.google_client_id,
        "redirect_uri": run.public_base_url + CALLBACK["google"],
        "scope": "openid email profile",
        "code_challenge_method": "S256",
        "prompt": "select_account",
    }
    for name, value in expected.items():
        check(params.get(name) == value, f"Google authorization {name}={params.get(name)!r}, expected {value!r}")
    for name in ("state", "nonce", "code_challenge"):
        check(TOKEN_CHARS.match(params.get(name, "")), f"Google authorization {name} is not 256-bit base64url")
    check("code_verifier" not in params, "the PKCE verifier must never leave the server")
    cookie = started["cookie"]
    check(cookie is not None, "GET /start (google) must set pt_oauth_tx")
    attributes = cookie.split("; ")
    check(attributes[0] == "pt_oauth_tx=" + sha256_hex(params["state"]), f"pt_oauth_tx is not SHA-256(state): {cookie}")
    for attribute in ("HttpOnly", "SameSite=Lax", "Path=" + CALLBACK["google"], f"Max-Age={TX_TTL_S}"):
        check(attribute in attributes, f"pt_oauth_tx lacks {attribute}: {cookie}")
    ok("302 to the provider: client_id, exact redirect_uri, scopes, S256 challenge, select_account")
    ok("pt_oauth_tx = SHA-256(state); HttpOnly; SameSite=Lax; callback path; Max-Age=600")

    run.google_email = run.email("google")
    run.google_sub = run.sub("google")
    identity = Identity(run.google_sub, run.google_email, True, {"name": "Gina Google"})
    returned = run.authorize(started, identity)
    response = run.callback("google", returned, started=started)
    run.first_sign_in.setdefault("google", time.monotonic())
    token = run.expect_signed_in("Google sign-in", response, "google")
    cleared = response.cookies().get("pt_oauth_tx", "")
    check("Max-Age=0" in cleared.split("; "), f"the callback must clear pt_oauth_tx: {cleared!r}")
    provider = run.idp.providers["google"]
    check(provider.token_failures == [], f"token endpoint failures: {provider.token_failures}")
    check(run.google_sub in provider.token_grants, "the API never redeemed the code")
    ok("token request: client secret, same redirect_uri, code_verifier matches the challenge")

    owner = run.me(token)
    check(owner["email"] == run.google_email and owner["role"] == "owner", f"/auth/me: {owner}")
    check(owner["display_name"] == "Gina Google", f"display name from the Google profile: {owner}")
    run.google_owner_id = owner["id"]
    ok(f"302 to /, pt_session set, pt_oauth_tx cleared; new owner {owner['id']} (role owner)")

    # The session cookie itself authenticates too.
    response = run.api("GET", "/api/v1/auth/me", {"Cookie": "pt_session=" + token})
    check(response.status == 200 and response.json()["owner"]["id"] == run.google_owner_id, "cookie session")

    response, _, _ = run.sign_in("google", Identity(run.google_sub, run.google_email, True))
    again = run.me(run.expect_signed_in("Google sign-in again", response, "google"))
    check(again["id"] == run.google_owner_id, f"a second sign-in must reach the same owner: {again}")
    ok("signing in again reaches the same owner")

    # What a page loaded before the dashboard moved to /app still asks for.
    response, _, _ = run.sign_in("google", Identity(run.google_sub, run.google_email, True), "/")
    legacy = run.me(run.expect_signed_in("Google sign-in with return_to=/", response, "google", "/app"))
    check(legacy["id"] == run.google_owner_id, f"return_to=/ must reach the same owner: {legacy}")
    ok("return_to=/ is taken as /app: signs in and lands on the dashboard")


def check_no_password(run):
    step("3. No password sign-in: /api/v1/auth/register and /api/v1/auth/login are gone")
    fresh_email = run.email("nopassword")
    for email in [run.google_email, fresh_email]:
        for path in RETIRED_PASSWORD_ROUTES:
            body = {"email": email, "password": "correct horse battery staple", "display_name": "No Password"}
            for method, payload in [("POST", json.dumps(body)), ("GET", None)]:
                headers = {"Content-Type": "application/json"} if payload else {}
                response = run.api(method, path, headers, payload)
                check(
                    response.status == 404 and response.json() == {"error": "Not found"},
                    f"{method} {path} ({email}): expected 404 Not found, got {response.status} {response.body!r}",
                )
                check(response.session_token() is None, f"{method} {path}: must not set pt_session")
    check(owners_matching(run, fresh_email) == 0, f"a retired password route created an account for {fresh_email}")
    ok("POST/GET /api/v1/auth/register and /api/v1/auth/login -> 404 Not found (Google-only and fresh email), no account")


def check_apple_linking(run):
    step("4. Apple: verified email links to the existing Google owner")
    started = run.start("apple")
    params = started["params"]
    expected = {
        "response_type": "code",
        "response_mode": "form_post",
        "client_id": run.args.apple_client_id,
        "redirect_uri": run.public_base_url + CALLBACK["apple"],
        "scope": "name email",
        "code_challenge_method": "S256",
    }
    for name, value in expected.items():
        check(params.get(name) == value, f"Apple authorization {name}={params.get(name)!r}, expected {value!r}")
    check(TOKEN_CHARS.match(params.get("nonce", "")) and TOKEN_CHARS.match(params.get("state", "")), "Apple state/nonce")
    check(started["cookie"] is None, "without COOKIE_SECURE no SameSite=None pt_oauth_tx cookie is set")
    ok("302 to Apple: response_mode=form_post, scope name email, S256 challenge")

    run.apple_link_sub = "001234." + secrets.token_hex(16) + ".1234"
    shouted = run.google_email.upper()
    identity = Identity(run.apple_link_sub, shouted, "true")
    returned = run.authorize(started, identity)
    grants_before = len(run.idp.providers["apple"].token_grants)
    response = run.callback("apple", returned, started=started)
    run.first_sign_in.setdefault("apple", time.monotonic())
    token = run.expect_signed_in("Apple sign-in (link)", response, "apple")
    owner = run.me(token)
    check(owner["id"] == run.google_owner_id, f"Apple must link to the Google owner, got {owner}")
    check(owner["email"] == run.google_email, f"the account email is unchanged: {owner}")
    apple = run.idp.providers["apple"]
    check(apple.token_failures == [], f"Apple token endpoint failures: {apple.token_failures}")
    check(len(apple.token_grants) == grants_before + 1, "the Apple code was not redeemed")
    ok("303 to /; email_verified \"true\" + same email (any case) -> same owner, no duplicate")
    ok("Apple client_secret: ES256 signature, kid, iss/sub/aud and 5-minute lifetime verified")

    response, _, _ = run.sign_in("apple", Identity(run.apple_link_sub, run.google_email, "true"))
    check(run.me(run.expect_signed_in("Apple again", response, "apple"))["id"] == run.google_owner_id, "Apple again")

    response, _, _ = run.sign_in("apple", Identity("001234." + secrets.token_hex(16) + ".9999", run.google_email, "true"))
    run.expect_auth_error("second Apple identity", response, "apple", "account_conflict")
    ok("another Apple identity with the same email -> auth_error=account_conflict")


def check_private_relay(run):
    step("5. Apple Private Relay, first-login name")
    relay = secrets.token_hex(5) + "@privaterelay.appleid.com"
    run.relay_sub = "001234." + secrets.token_hex(16) + ".0001"
    run.relay_identity = (run.relay_sub, relay)
    user = json.dumps({"name": {"firstName": "Lucía", "lastName": "Gómez"}, "email": relay}, ensure_ascii=False)
    response, _, _ = run.sign_in("apple", Identity(run.relay_sub, relay, "true"), user=user)
    owner = run.me(run.expect_signed_in("Apple relay sign-in", response, "apple"))
    check(owner["email"] == relay and owner["display_name"] == "Lucía Gómez", f"relay owner: {owner}")
    check(owner["id"] != run.google_owner_id and owner["role"] == "owner", f"relay owner: {owner}")
    run.relay_owner_id = owner["id"]
    ok(f"new owner {owner['id']}: {relay}, display_name 'Lucía Gómez'")

    response, _, _ = run.sign_in("apple", Identity(run.relay_sub, relay, "true"))
    again = run.me(run.expect_signed_in("Apple relay again", response, "apple"))
    check(again["id"] == run.relay_owner_id and again["display_name"] == "Lucía Gómez", f"relay again: {again}")
    ok("signing in again without user: same owner, name kept")

    anonymous = secrets.token_hex(5) + "@privaterelay.appleid.com"
    response, _, _ = run.sign_in("apple", Identity("001234." + secrets.token_hex(16) + ".0002", anonymous, True))
    owner = run.me(run.expect_signed_in("Apple relay without a name", response, "apple"))
    check(owner["display_name"] == "Pet Owner", f"a relay account without a name: {owner}")
    ok("a relay account without user JSON is named 'Pet Owner' (never the random local part)")


def owners_matching(run, email):
    response = run.api("GET", "/api/v1/admin/owners?q=" + urllib.parse.quote(email), {"Authorization": "Bearer " + run.admin_token})
    check(response.status == 200, f"GET /api/v1/admin/owners: {response.status}")
    return response.json()["total"]


def check_unverified(run):
    step("6. Unverified emails never create or take over accounts")
    for provider, verified in [("google", False), ("apple", "false")]:
        response, _, _ = run.sign_in(provider, Identity(run.sub("takeover"), run.google_email, verified))
        run.expect_auth_error(f"{provider} unverified takeover", response, provider, "unverified_email")
    ok("email_verified false / \"false\" with an existing owner's email -> unverified_email, no session")

    for provider, verified in [("google", False), ("apple", "false"), ("google", None)]:
        email = run.email(f"unverified-{provider}-{secrets.token_hex(2)}")
        claims = {"email_verified": None} if verified is None else {}
        response, _, _ = run.sign_in(provider, Identity(run.sub("unverified"), email, verified, claims))
        run.expect_auth_error(f"{provider} unverified new", response, provider, "unverified_email")
        check(owners_matching(run, email) == 0, f"an account was created for the unverified {email}")
    ok("unverified (or missing email_verified) new emails -> unverified_email, no account created")

    response, _, _ = run.sign_in("google", Identity(run.sub("noemail"), None, True, {"email": None}))
    run.expect_auth_error("no email", response, "google", "unverified_email")
    ok("an id_token without email -> unverified_email")


def check_replay_and_tampering(run):
    step("7. Replay, CSRF and tampering")
    # A used state (Google).
    started = run.start("google")
    returned = run.authorize(started, Identity(run.google_sub, run.google_email, True))
    run.expect_signed_in("Google", run.callback("google", returned, started=started), "google")
    run.expect_auth_error("replayed Google state", run.callback("google", returned, started=started), "google", "invalid_state")
    ok("replaying a used Google callback -> invalid_state")

    # A used state (Apple).
    started = run.start("apple")
    returned = run.authorize(started, Identity(run.relay_sub, run.relay_identity[1], "true"))
    run.expect_signed_in("Apple", run.callback("apple", returned, started=started), "apple")
    run.expect_auth_error("replayed Apple state", run.callback("apple", returned, started=started), "apple", "invalid_state")
    ok("replaying a used Apple form_post -> invalid_state")

    # No cookie, someone else's cookie; the real browser still finishes.
    started = run.start("google", "/admin")
    other = run.start("google")
    returned = run.authorize(started, Identity(run.google_sub, run.google_email, True))
    run.expect_auth_error("no pt_oauth_tx", run.callback("google", returned, cookie=None), "google", "invalid_state")
    run.expect_auth_error(
        "another sign-in's pt_oauth_tx",
        run.callback("google", returned, cookie=cookie_pair(other["cookie"])),
        "google",
        "invalid_state",
    )
    run.expect_signed_in(
        "Google with its own cookie", run.callback("google", returned, started=started), "google", "/admin"
    )
    ok("Google callback without pt_oauth_tx / with another sign-in's -> invalid_state; the owner's browser finishes")

    # A Google state on the Apple callback.
    started = run.start("google")
    response = run.api(
        "POST",
        CALLBACK["apple"],
        {"Content-Type": "application/x-www-form-urlencoded"},
        urllib.parse.urlencode({"state": started["params"]["state"], "code": "x"}),
    )
    run.expect_auth_error("Google state at Apple", response, "apple", "invalid_state")
    ok("a Google state posted to the Apple callback -> invalid_state")

    for label, identity in [
        ("wrong nonce", Identity(run.google_sub, run.google_email, True, {"nonce": "not-the-nonce"})),
        ("tampered signature", Identity(run.google_sub, run.google_email, True, tamper=True)),
        ("wrong audience", Identity(run.google_sub, run.google_email, True, {"aud": "someone-else"})),
        ("wrong issuer", Identity(run.google_sub, run.google_email, True, {"iss": "https://accounts.google.com"})),
        ("expired", Identity(run.google_sub, run.google_email, True, {"exp": int(time.time()) - 600})),
        ("issued in the future", Identity(run.google_sub, run.google_email, True, {"iat": int(time.time()) + 600})),
    ]:
        response, _, _ = run.sign_in("google", identity)
        run.expect_auth_error(label, response, "google", "provider_error")
    response, _, _ = run.sign_in("apple", Identity(run.relay_sub, run.relay_identity[1], "true", tamper=True))
    run.expect_auth_error("Apple tampered", response, "apple", "provider_error")
    ok("wrong nonce / tampered signature / wrong aud or iss / expired / future iat -> provider_error")

    response, _, _ = run.sign_in("google", Identity(run.google_sub, run.google_email, True, error="access_denied"), "/admin")
    run.expect_auth_error("cancelled", response, "google", "cancelled", "/admin")
    response, _, _ = run.sign_in("apple", Identity(run.relay_sub, None, "true", error="user_cancelled_authorize"))
    run.expect_auth_error("Apple cancelled", response, "apple", "cancelled")
    ok("cancelling at the provider -> auth_error=cancelled, return_to kept")


def check_key_rotation(run):
    step("8. JWK Set key rotation")
    # Forced refreshes are rate-limited: give this run's first sign-ins (which
    # may have forced one, after an earlier run's keys) time to age out.
    for provider in ("google", "apple"):
        wait = run.first_sign_in[provider] + REFRESH_INTERVAL_S + 1 - time.monotonic()
        if wait > 0:
            log(f"    ..  waiting {wait:.1f} s for the {provider} JWK Set refresh budget")
            time.sleep(wait)

    new_key = RsaKey("verify-oauth-rotated-" + secrets.token_hex(4))
    for provider, identity, label in [
        ("google", Identity(run.google_sub, run.google_email, True), "google"),
        ("apple", Identity(run.relay_sub, run.relay_identity[1], "true"), "apple"),
    ]:
        state = run.idp.providers[provider]
        run.idp.rotate(provider, new_key)
        before = state.jwks_requests
        response, _, _ = run.sign_in(provider, identity)
        owner = run.me(run.expect_signed_in(f"{label} after rotation", response, provider))
        expected_owner = run.google_owner_id if provider == "google" else run.relay_owner_id
        check(owner["id"] == expected_owner, f"{label} after rotation reached {owner}")
        check(state.jwks_requests == before + 1, f"{label}: expected one JWK Set fetch, got {state.jwks_requests - before}")
        ok(f"{label}: new kid {new_key.kid}, old key gone -> one JWK Set refresh, signed in")

    # A kid nobody published: refused; repeated, no further JWK Set requests.
    state = run.idp.providers["google"]
    for attempt in range(3):
        before = state.jwks_requests
        response, _, _ = run.sign_in("google", Identity(run.google_sub, run.google_email, True, kid="never-published"))
        run.expect_auth_error("unpublished kid", response, "google", "provider_error")
        if attempt > 0:
            check(state.jwks_requests == before, "forced JWK Set refreshes must be rate-limited")
    ok("an unpublished kid -> provider_error; repeated attempts fetch nothing (rate-limited)")


def check_admin_bootstrap(run):
    step("9. ADMIN_EMAILS bootstrap through Google sign-in")
    email = run.args.admin_email.strip().lower()
    # A stable subject, so re-runs sign in to the same identity.
    sub = "verify-oauth-admin-" + hashlib.sha256(email.encode()).hexdigest()[:20]
    response, _, _ = run.sign_in("google", Identity(sub, email, True, {"name": "OAuth Admin"}), "/admin")
    run.admin_token = run.expect_signed_in("admin sign-in", response, "google", "/admin")
    owner = run.me(run.admin_token)
    check(owner["email"] == email and owner["role"] == "admin", f"{email} must be an admin: {owner}")
    overview = run.api("GET", "/api/v1/admin/overview", {"Authorization": "Bearer " + run.admin_token})
    check(overview.status == 200, f"GET /api/v1/admin/overview as the OAuth admin: {overview.status}")
    ok(f"{email} (in ADMIN_EMAILS) -> 302 to /admin, role admin, /api/v1/admin/overview 200")

    run.plain_email = run.email("plain")
    run.plain_sub = run.sub("plain")
    response, _, _ = run.sign_in("google", Identity(run.plain_sub, run.plain_email, True))
    plain = run.me(run.expect_signed_in("plain", response, "google"))
    check(plain["role"] == "owner", "a non-listed email")
    run.plain_owner_id = plain["id"]
    ok("an email not in ADMIN_EMAILS -> role owner")


def utc_instant(value):
    """An RFC 3339 UTC timestamp as a sortable (seconds, microseconds) pair."""
    match = RFC3339_UTC.match(value) if isinstance(value, str) else None
    check(match is not None, f"not an RFC 3339 UTC timestamp: {value!r}")
    fraction = (match.group(2) or "").ljust(6, "0")[:6]
    return match.group(1), int(fraction)


def admin_get(run, path):
    response = run.api("GET", path, {"Authorization": "Bearer " + run.admin_token})
    check(response.status == 200, f"GET {path} as the admin: {response.status} {response.body[:200]!r}")
    check(response.header("Cache-Control") == "no-store", f"GET {path} must be no-store")
    return response


def check_identities(run):
    step("10. Admin member detail: linked Google / Apple identities, never the subject")
    relay_email = run.relay_identity[1]
    for label, owner_id, email, expected, subjects in [
        ("Google-only", run.plain_owner_id, run.plain_email, [("google", run.plain_email)], [run.plain_sub]),
        ("Apple-only (Private Relay)", run.relay_owner_id, relay_email, [("apple", relay_email)], [run.relay_sub]),
        (
            "Google + Apple (linked by verified email)",
            run.google_owner_id,
            run.google_email,
            [("google", run.google_email), ("apple", run.google_email)],
            [run.google_sub, run.apple_link_sub],
        ),
    ]:
        response = admin_get(run, f"/api/v1/admin/owners/{owner_id}")
        detail = response.json()
        check(detail.get("id") == owner_id and detail.get("email") == email, f"{label}: {detail}")
        identities = detail.get("identities")
        check(isinstance(identities, list), f"{label}: no identities list in {sorted(detail)}")
        got = [(identity.get("provider"), identity.get("email")) for identity in identities]
        check(got == expected, f"{label}: identities {got}, expected {expected}")
        for identity in identities:
            check(set(identity) == IDENTITY_KEYS, f"{label}: identity fields {sorted(identity)}")
            check(identity["email_verified"] is True, f"{label}: the provider verified the email: {identity}")
        instants = [utc_instant(identity["created_at"]) for identity in identities]
        check(instants == sorted(instants), f"{label}: identities must be oldest first: {identities}")
        body = response.body.decode("utf-8")
        for subject in subjects:
            check(subject not in body, f"{label}: a provider subject leaked into the admin response")
        check("subject" not in body, f"{label}: the admin response names a subject field")
        ok(f"{label}: identities {[provider for provider, _ in got]}, verified, oldest first, no subject")


def demo_login(run, email, headers=None):
    all_headers = {"Content-Type": "application/json"}
    all_headers.update(headers or {})
    return run.api("POST", DEMO_LOGIN, all_headers, json.dumps({"email": email}))


def dev_session(run, body, headers=None, content_type="application/json"):
    """POST /api/v1/auth/dev-session; `body` is a dict (sent as JSON) or raw
    text. No Origin header unless `headers` sets one: scripts send none."""
    all_headers = {"Content-Type": content_type}
    all_headers.update(headers or {})
    raw = body if isinstance(body, str) else json.dumps(body)
    return run.api("POST", DEV_SESSION, all_headers, raw)


def expect_refused(label, response, status, message):
    check(
        response.status == status and response.json() == {"error": message},
        f"{label}: expected {status} {message!r}, got {response.status} {response.body[:200]!r}",
    )
    check(response.header("Cache-Control") == "no-store", f"{label}: must be no-store")
    check(response.session_token() is None, f"{label}: must not set pt_session")


# The demo login refusals are the same shape.
expect_demo_refused = expect_refused


def expect_session(run, label, response, owner_id=None):
    """200 with the owner and a session token that is also the HttpOnly
    cookie, accepted by /api/v1/auth/me. Returns (token, owner)."""
    check(response.status == 200, f"{label}: expected 200, got {response.status} {response.body[:200]!r}")
    check(response.header("Cache-Control") == "no-store", f"{label}: must be no-store")
    payload = response.json()
    check(set(payload) == {"owner", "session_token"}, f"{label}: payload {sorted(payload)}")
    owner = payload["owner"]
    check(set(owner) == OWNER_KEYS, f"{label}: owner fields {sorted(owner)}")
    check("password" not in response.body.decode("utf-8"), f"{label}: the response mentions a password")
    if owner_id is not None:
        check(owner["id"] == owner_id, f"{label}: signed in to {owner}, expected {owner_id}")
    token = response.session_token()
    check(token is not None and SESSION_TOKEN.match(token), f"{label}: no pt_session cookie")
    check(payload["session_token"] == token, f"{label}: the body and cookie tokens differ")
    cookie = response.cookies()["pt_session"]
    for attribute in ("HttpOnly", "SameSite=Lax", "Path=/", "Max-Age=604800"):
        check(attribute in cookie.split("; "), f"{label}: pt_session cookie lacks {attribute}: {cookie}")
    me = run.api("GET", "/api/v1/auth/me", {"Cookie": "pt_session=" + token})
    check(me.status == 200 and me.json()["owner"]["id"] == owner["id"], f"{label}: the cookie session: {me.status}")
    return token, owner


def expect_demo_signed_in(run, label, response, owner_id):
    """200 with the owner and a session token that is also the HttpOnly cookie."""
    token, _owner = expect_session(run, label, response, owner_id)
    return token


def identities_of(run, owner_id):
    detail = admin_get(run, f"/api/v1/admin/owners/{owner_id}").json()
    return [(identity["provider"], identity["email"]) for identity in detail["identities"]]


def check_dev_session(run):
    step(f"11. POST {DEV_SESSION} (DEV_AUTH_ENABLED {'on' if run.dev_auth_enabled else 'off'})")
    for method in ("GET", "PUT", "PATCH", "DELETE"):
        response = run.api(method, DEV_SESSION)
        check(
            response.status == 405 and response.header("Allow") == "POST",
            f"{method} {DEV_SESSION}: expected 405 allow POST, got {response.status} {response.headers}",
        )
    ok("other methods -> 405 allow: POST")

    email = run.email("dev")
    if not run.dev_auth_enabled:
        for label, body, headers, content_type in [
            ("a new email", {"email": email, "display_name": "Dev"}, None, "application/json"),
            ("an existing OAuth owner", {"email": run.google_email}, None, "application/json"),
            ("the admin, with a role", {"email": run.args.admin_email, "role": "admin"}, None, "application/json"),
            ("a cross-origin Origin", {"email": email}, {"Origin": "https://evil.example"}, "application/json"),
            ("invalid JSON", "{", None, "application/json"),
            ("text/plain", "email", None, "text/plain"),
        ]:
            response = dev_session(run, body, headers, content_type)
            expect_refused(f"dev-session without DEV_AUTH_ENABLED ({label})", response, 404, "Not found")
        check(owners_matching(run, email) == 0, f"dev-session created {email} without DEV_AUTH_ENABLED")
        ok("without DEV_AUTH_ENABLED -> 404 Not found, no-store, for every request: no session, no account")
        return

    # Refusals, all before any account exists.
    for origin in ["https://evil.example", "null"]:
        response = dev_session(run, {"email": email}, {"Origin": origin})
        expect_refused(f"cross-origin dev-session ({origin})", response, 403, "Cross-origin request rejected")
    ok("a cross-origin Origin -> 403, no session")

    response = dev_session(run, json.dumps({"email": email}), content_type="text/plain")
    expect_refused("text/plain dev-session", response, 415, "Unsupported media type")
    for body, message in [
        ("{", "Request body must be valid JSON"),
        ("[]", "Request body must be a JSON object"),
        ({}, "Missing required field: email"),
        ({"display_name": "Dev"}, "Missing required field: email"),
        ({"email": 1}, "Invalid field email: expected string, got integer"),
        ({"email": "not-an-email"}, "email must be a valid email address"),
        ({"email": "dev@localhost"}, "email must be a valid email address"),
        ({"email": email, "display_name": 7}, "Invalid field display_name: expected string, got integer"),
        ({"email": email, "display_name": "   "}, "display_name must be between 1 and 60 characters long"),
        ({"email": email, "display_name": "x" * 61}, "display_name must be between 1 and 60 characters long"),
    ]:
        expect_refused(f"dev-session body {body!r}", dev_session(run, body), 400, message)
    check(owners_matching(run, email) == 0, f"a refused dev-session created {email}")
    ok("text/plain -> 415; invalid JSON, no email, bad email or display_name -> 400; no account created")

    # A new account: normalised email, a role in the body ignored, the name
    # from the local part.
    response = dev_session(run, {"email": "  " + email.upper() + " ", "role": "admin"})
    token, owner = expect_session(run, "dev-session of a new email", response)
    local = email.split("@", 1)[0]
    check(
        owner["email"] == email
        and owner["role"] == "owner"
        and owner["display_name"] == local
        and owner["community_handle"] is None,
        f"a new dev-session owner: {owner}",
    )
    check(identities_of(run, owner["id"]) == [], f"a dev-session owner has no linked identity: {owner['id']}")
    ok(
        f"a new email (padded, uppercase, \"role\": \"admin\") -> 200, owner {owner['id']}: "
        f"role owner, named {local!r}, no identity"
    )

    # Signing in again: the same owner, untouched; a new session; both valid.
    for label, headers in [("again", None), ("same-origin", {"Origin": run.base_url})]:
        response = dev_session(run, {"email": email, "display_name": "Renamed Dev", "role": "admin"}, headers)
        again_token, again = expect_session(run, f"dev-session {label}", response, owner["id"])
        check(again == owner, f"dev-session {label} must leave the owner untouched: {again} != {owner}")
        check(again_token != token, f"dev-session {label} must start a new session")
    check(run.me(token)["id"] == owner["id"], "the first dev-session must stay valid")
    ok("signing in again (another name, a role, a same-origin Origin) -> the same, untouched owner, a new session")

    explicit_email = run.email("dev-named")
    response = dev_session(run, {"email": explicit_email, "display_name": "  Dev Named  "})
    _, named = expect_session(run, "dev-session with a display name", response)
    check(named["display_name"] == "Dev Named" and named["email"] == explicit_email, f"{named}")
    response = dev_session(run, {"email": run.email("dev-null"), "display_name": None})
    _, unnamed = expect_session(run, "dev-session with display_name null", response)
    check(unnamed["display_name"] == unnamed["email"].split("@", 1)[0], f"display_name null: {unnamed}")
    long_local = f"oauth-dev-long-{run.run_id}-" + "x" * 60
    response = dev_session(run, {"email": long_local + "@example.com"})
    _, long_owner = expect_session(run, "dev-session with a long local part", response)
    check(long_owner["display_name"] == long_local[:60], f"the fallback name must be cut to 60: {long_owner}")
    ok("display_name trimmed when given; null or absent -> the email's local part, cut to 60 characters")

    # Existing accounts keep their name, role and identities.
    before = identities_of(run, run.google_owner_id)
    response = dev_session(run, {"email": run.google_email.upper(), "display_name": "Not Gina"})
    _, google_owner = expect_session(run, "dev-session of the Google + Apple owner", response, run.google_owner_id)
    check(
        google_owner["display_name"] == "Gina Google" and google_owner["role"] == "owner",
        f"the Google + Apple owner changed: {google_owner}",
    )
    check(identities_of(run, run.google_owner_id) == before, "dev-session changed the owner's linked identities")
    admin_before = run.me(run.admin_token)
    response = dev_session(run, {"email": run.args.admin_email, "display_name": "Not Admin", "role": "owner"})
    _, admin = expect_session(run, "dev-session of the ADMIN_EMAILS admin", response, admin_before["id"])
    check(admin == admin_before and admin["role"] == "admin", f"the admin changed: {admin} != {admin_before}")
    ok("the Google + Apple owner and the admin keep their name, role and identities")


def check_demo_login(run):
    demo_mode = run.demo_mode
    step(f"12. POST {DEMO_LOGIN} (DEMO_MODE {'on' if demo_mode else 'off'})")
    for method in ("GET", "PUT", "PATCH", "DELETE"):
        response = run.api(method, DEMO_LOGIN)
        check(
            response.status == 405 and response.header("Allow") == "POST",
            f"{method} {DEMO_LOGIN}: expected 405 allow POST, got {response.status} {response.headers}",
        )
    ok("other methods -> 405 allow: POST")

    demo_email = f"oauth-demo-{run.run_id}{DEMO_EMAIL_SUFFIX}"
    if not demo_mode:
        for email in [demo_email, "sofia@demo.local", run.google_email, run.args.admin_email]:
            expect_demo_refused(f"demo login of {email} without DEMO_MODE", demo_login(run, email), 404, "Not found")
        ok("without DEMO_MODE -> 404 Not found for every email, no session (DEMO_MODE=true runs the rest)")
        return

    response = demo_login(run, demo_email, {"Origin": "https://evil.example"})
    expect_demo_refused("cross-origin demo login", response, 403, "Cross-origin request rejected")
    ok("a cross-origin Origin -> 403, no session")

    for email in [
        run.google_email,
        run.relay_identity[1],
        run.args.admin_email,
        run.google_email.upper(),
        f"oauth-demo-{run.run_id}@demo.local.evil.example",
    ]:
        response = demo_login(run, email)
        expect_demo_refused(f"demo login of {email}", response, 403, "Demo login is only allowed for @demo.local accounts")
    ok("real accounts (Google, Apple relay, the admin) and look-alike domains -> 403, no session")

    expect_demo_refused("unknown demo account", demo_login(run, demo_email), 404, "Demo account not found")
    check(owners_matching(run, demo_email) == 0, "demo login must never create an account")
    ok("an unknown @demo.local email -> 404 Demo account not found, no account created")

    # A passwordless @demo.local account created through Google sign-in.
    response, _, _ = run.sign_in("google", Identity(run.sub("demo"), demo_email, True, {"name": "Demo Google"}))
    google_demo = run.me(run.expect_signed_in("Google sign-in of a demo email", response, "google"))
    body = json.dumps({"email": demo_email, "password": "any password at all"})
    response = run.api("POST", "/api/v1/auth/login", {"Content-Type": "application/json"}, body)
    check(response.status == 404, f"password sign-in must not exist for demo accounts either: {response.status}")
    for variant in [demo_email, "  " + demo_email.upper() + " "]:
        expect_demo_signed_in(run, f"demo login of {variant!r}", demo_login(run, variant), google_demo["id"])
    origin = run.base_url
    response = demo_login(run, demo_email, {"Origin": origin})
    expect_demo_signed_in(run, f"same-origin demo login ({origin})", response, google_demo["id"])
    ok("a @demo.local account created through Google sign-in -> 200, owner + session token + HttpOnly pt_session (email normalised)")

    # A @demo.local account created through the development sign-in, like
    # scripts/simulate_community.py seeds them.
    dev_demo_email = f"oauth-demo-dev-{run.run_id}{DEMO_EMAIL_SUFFIX}"
    if run.dev_auth_enabled:
        response = dev_session(run, {"email": dev_demo_email, "display_name": "Demo Dev"})
        _, dev_demo = expect_session(run, f"dev-session of {dev_demo_email}", response)
        expect_demo_signed_in(run, "demo login of a dev-session account", demo_login(run, dev_demo_email), dev_demo["id"])
        ok("a @demo.local account created through POST /api/v1/auth/dev-session -> 200")
    else:
        log(f"    ..  DEV_AUTH_ENABLED is off: no {DEV_SESSION} demo account to sign in to")

    # Accounts this script made (in this or earlier runs) are not seeded ones.
    accounts = run.api("GET", "/api/v1/auth/demo-accounts").json().get("accounts", [])
    seeded = [account for account in accounts if not account.get("email", "").startswith("oauth-demo-")]
    if seeded:
        email = seeded[0]["email"]
        expect_demo_signed_in(run, f"demo login of seeded {email}", demo_login(run, email), owner_id_by_email(run, email))
        ok(f"a seeded demo account ({email}) -> 200")
    else:
        log("    ..  no seeded demo account (run scripts/simulate_community.py to check one too)")


def owner_id_by_email(run, email):
    response = admin_get(run, "/api/v1/admin/owners?q=" + urllib.parse.quote(email))
    matches = [owner for owner in response.json()["owners"] if owner["email"] == email]
    check(len(matches) == 1, f"admin owner search for {email}: {matches}")
    return matches[0]["id"]


def check_static_ui(run):
    step("13. Sign-in UI: Google, Apple and demo only; no password forms, no HTML sinks, strict CSP")
    for path, present, absent in [
        (
            "/app",
            ["auth-providers", "auth-providers-empty", "auth-error", "auth-demo"],
            ["auth-login", "auth-register", "auth-tab-login", "auth-tab-register", "login-password", "register-password"],
        ),
        (
            "/admin",
            ["gate-providers", "gate-providers-empty", "gate-error", "gate-demo"],
            ["gate-login", "gate-email", "gate-password", "gate-submit"],
        ),
    ]:
        response = run.api("GET", path)
        check(response.status == 200, f"GET {path}: {response.status}")
        check(response.header("Content-Type") == "text/html; charset=utf-8", f"GET {path}: {response.headers}")
        page = response.body.decode("utf-8")
        policies = re.findall(r'http-equiv="Content-Security-Policy"\s+content="([^"]*)"', page)
        check(policies == [STRICT_CSP], f"GET {path}: Content-Security-Policy {policies}")
        for element in present:
            check(f'id="{element}"' in page, f"GET {path}: no #{element}")
        for element in absent:
            check(f'id="{element}"' not in page, f"GET {path}: #{element} is still there")
        check(not re.search(r"type\s*=\s*\"?password", page, re.IGNORECASE), f"GET {path}: a password field")
        for password in ("demo-pet-tracker", "demo-internet-of-dogs"):
            check(password not in page, f"GET {path}: mentions the demo password {password}")
        check(not re.search(r"<script(?![^>]*\bsrc=)[^>]*>", page, re.IGNORECASE), f"GET {path}: an inline script")
        check(not re.search(r"\son[a-z]+\s*=", page, re.IGNORECASE), f"GET {path}: an inline event handler")
    ok("/app and /admin: strict CSP, provider containers, no password field, no inline script or handler")

    for name in STATIC_MODULES:
        path = "/static/" + name
        response = run.api("GET", path)
        check(response.status == 200, f"GET {path}: {response.status}")
        check(response.header("Content-Type") == "text/javascript; charset=utf-8", f"GET {path}: {response.headers}")
        source = response.body.decode("utf-8")
        for sink in HTML_SINKS:
            check(sink not in source, f"{path} uses {sink}")
        for needle in ["DEMO_PASSWORD", "demo-pet-tracker", "demo-internet-of-dogs", "/api/v1/auth/login", "/api/v1/auth/register"]:
            check(needle not in source, f"{path} still references {needle}")
        if name == "auth.js":
            check("/api/v1/auth/oauth/" in source, "auth.js must link to the OAuth start route")
        if name in ("api.js", "admin-api.js"):
            check(DEMO_LOGIN in source, f"{name} must sign in to demo accounts with {DEMO_LOGIN}")
    ok(f"{len(STATIC_MODULES)} modules: no HTML sink, no demo password, no password login or registration call")

    # The links auth.js builds: encodeURIComponent(return_to).
    for provider in ("google", "apple"):
        for return_to in ("/app", "/admin"):
            path = f"/api/v1/auth/oauth/{provider}/start?return_to=" + urllib.parse.quote(return_to, safe="")
            response = run.api("GET", path)
            check(response.status == 302, f"GET {path} (as the UI links it): {response.status} {response.body[:200]!r}")
    ok("the UI's sign-in links (google/apple, return_to /app and /admin) -> 302 to the provider")


def exchange_mobile_code(run, code, code_verifier=None):
    """POST /api/v1/auth/oauth/mobile-exchange as the app does (no Origin)."""
    payload = {"code": code}
    if code_verifier is not None:
        payload["code_verifier"] = code_verifier
    return post_mobile_exchange(run, json.dumps(payload))


def post_mobile_exchange(run, body, content_type="application/json"):
    return run.api("POST", MOBILE_EXCHANGE, {"Content-Type": content_type}, body)


def expect_mobile_code(label, response, provider):
    """The callback of a mobile sign-in: a redirect to the app with a code,
    and no session cookie. Returns the code."""
    status = 302 if provider == "google" else 303
    location = response.header("Location") or ""
    prefix = MOBILE_CALLBACK + "?code="
    check(
        response.status == status and location.startswith(prefix),
        f"{label}: expected {status} to {prefix}..., got {response.status} to {location!r}",
    )
    check(response.header("Cache-Control") == "no-store", f"{label}: the callback must be no-store")
    check(response.session_token() is None, f"{label}: a mobile sign-in must not set pt_session")
    code = location[len(prefix):]
    check(MOBILE_CODE.match(code), f"{label}: the code is not ptm_ + 64 hex digits: {code!r}")
    return code


def expect_mobile_error(label, response, provider, code):
    status = 302 if provider == "google" else 303
    expected = f"{MOBILE_CALLBACK}?auth_error={code}"
    check(
        response.status == status and response.header("Location") == expected,
        f"{label}: expected {status} to {expected}, got {response.status} to {response.header('Location')}",
    )
    check(response.session_token() is None, f"{label}: a failed sign-in must not set pt_session")
    check(response.header("Cache-Control") == "no-store", f"{label}: the callback must be no-store")


def expect_exchanged(run, label, response, owner_id=None):
    """200 {"owner", "session_token"}: no cookie, a Bearer token for /auth/me."""
    check(response.status == 200, f"{label}: expected 200, got {response.status} {response.body[:200]!r}")
    check(response.header("Cache-Control") == "no-store", f"{label}: must be no-store")
    check(not response.all("Set-Cookie"), f"{label}: the exchange must not set cookies: {response.all('Set-Cookie')}")
    payload = response.json()
    check(list(payload) == ["owner", "session_token"], f"{label}: payload keys {list(payload)}")
    owner = payload["owner"]
    check(set(owner) == OWNER_KEYS, f"{label}: owner fields {sorted(owner)}")
    token = payload["session_token"]
    check(SESSION_TOKEN.match(token), f"{label}: session_token is not pts_ + 64 hex digits")
    if owner_id is not None:
        check(owner["id"] == owner_id, f"{label}: signed in to {owner}, expected {owner_id}")
    check(run.me(token)["id"] == owner["id"], f"{label}: /auth/me with the Bearer token")
    return token, owner


def check_mobile_handoff(run):
    step("14. Mobile handoff: return_to=mobile -> app callback code -> POST mobile-exchange")
    email = run.email("mobile")
    sub = run.sub("mobile")
    identity = Identity(sub, email, True, {"name": "Mo Bile"})
    verifier = secrets.token_urlsafe(32)
    challenge = s256(verifier)
    response, started, _ = run.sign_in("google", identity, "mobile", code_challenge=challenge)
    check(
        challenge not in started["location"] and TOKEN_CHARS.match(started["params"].get("code_challenge", "")),
        "the provider gets the API's own challenge, never the app's",
    )
    check(started["cookie"] is not None, "a mobile Google sign-in still sets pt_oauth_tx")
    state = started["params"].get("state", "")
    check(
        state.startswith("mobile.") and TOKEN_CHARS.match(state[len("mobile."):]),
        f"a mobile sign-in's state is mobile. + 256-bit base64url: {state!r}",
    )
    code = expect_mobile_code("Google mobile sign-in", response, "google")
    cleared = response.cookies().get("pt_oauth_tx", "")
    check("Max-Age=0" in cleared.split("; "), f"the mobile callback must clear pt_oauth_tx: {cleared!r}")
    unused = run.api("GET", "/api/v1/auth/me", {"Authorization": "Bearer " + code})
    check(unused.status == 401, f"a mobile code is not a Bearer token: {unused.status}")
    ok("Google: 302 to internetofdogs://auth/callback?code=ptm_..., no pt_session, pt_oauth_tx cleared")

    # Another app that received the redirect has the code, and at most the
    # challenge, but not the verifier.
    for label, value in [
        ("missing code_verifier", None),
        ("wrong code_verifier", secrets.token_urlsafe(32)),
        ("the challenge as code_verifier", challenge),
        ("empty code_verifier", ""),
    ]:
        expect_refused(label, exchange_mobile_code(run, code, value), 401, MOBILE_INVALID_CODE)
    ok("the code without its code_verifier, or with a wrong one -> 401, no session")

    token, owner = expect_exchanged(run, "mobile exchange", exchange_mobile_code(run, code, verifier))
    check(owner["email"] == email and owner["display_name"] == "Mo Bile", f"mobile owner: {owner}")
    check(owner["role"] == "owner", f"mobile owner role: {owner}")
    mobile_owner_id = owner["id"]
    ok(f"POST {MOBILE_EXCHANGE} -> 200 owner + pts_ session_token (no cookie); new owner {mobile_owner_id}")

    replay = exchange_mobile_code(run, code, verifier)
    expect_refused("replayed mobile code", replay, 401, MOBILE_INVALID_CODE)
    check(run.me(token)["id"] == mobile_owner_id, "the first exchange's session survives a replay")
    ok("the code works once: replaying it -> 401, the session stays valid")

    response, _, _ = run.sign_in("google", Identity(sub, email, True))
    web = run.me(run.expect_signed_in("Google web sign-in of the mobile account", response, "google"))
    check(web["id"] == mobile_owner_id, f"the web sign-in must reach the mobile owner: {web}")
    ok("the same Google identity on the web -> the same owner")

    apple_sub = "001234." + secrets.token_hex(16) + ".7777"
    apple_verifier = secrets.token_urlsafe(32)
    response, started, _ = run.sign_in(
        "apple", Identity(apple_sub, email, "true"), "mobile", code_challenge=s256(apple_verifier)
    )
    apple_code = expect_mobile_code("Apple mobile sign-in", response, "apple")
    expect_refused("another sign-in's verifier", exchange_mobile_code(run, apple_code, verifier), 401, MOBILE_INVALID_CODE)
    expect_exchanged(run, "Apple mobile exchange", exchange_mobile_code(run, apple_code, apple_verifier), mobile_owner_id)
    ok("Apple (303, form_post) -> app callback code, bound to its own verifier; verified email links to the same owner")

    response, _, _ = run.sign_in("google", Identity(sub, email, True), "mobile")
    old_code = expect_mobile_code("mobile sign-in without a challenge", response, "google")
    refused = exchange_mobile_code(run, old_code, verifier)
    expect_refused("a verifier for a sign-in without a challenge", refused, 401, MOBILE_INVALID_CODE)
    expect_exchanged(run, "exchange without PKCE", exchange_mobile_code(run, old_code), mobile_owner_id)
    ok("a sign-in without a code_challenge (an older app) needs no verifier, and refuses one")

    response, _, _ = run.sign_in("google", Identity(sub, email, True, error="access_denied"), "mobile")
    expect_mobile_error("mobile cancelled", response, "google", "cancelled")
    response, _, _ = run.sign_in("apple", Identity(apple_sub, None, "true", error="user_cancelled_authorize"), "mobile")
    expect_mobile_error("Apple mobile cancelled", response, "apple", "cancelled")
    unverified = run.email("mobile-unverified")
    response, _, _ = run.sign_in("google", Identity(run.sub("mobile-unverified"), unverified, False), "mobile")
    expect_mobile_error("mobile unverified", response, "google", "unverified_email")
    check(owners_matching(run, unverified) == 0, f"an account was created for the unverified {unverified}")
    started = run.start("google", "mobile")
    returned = run.authorize(started, Identity(sub, email, True))
    expect_mobile_code("mobile sign-in", run.callback("google", returned, started=started), "google")
    expect_mobile_error("replayed mobile state", run.callback("google", returned, started=started), "google", "invalid_state")
    forged = run.api("GET", CALLBACK["google"] + "?code=x&state=mobile." + secrets.token_urlsafe(32))
    expect_mobile_error("unknown mobile state", forged, "google", "invalid_state")
    ok("cancelled / unverified / replayed or unknown mobile sign-ins -> internetofdogs://auth/callback?auth_error=..., no code")

    hex64 = secrets.token_hex(32)
    for label, value in [
        ("unknown code", "ptm_" + hex64),
        ("uppercase code", "ptm_" + hex64.upper()),
        ("session token as code", token),
        ("short code", "ptm_" + hex64[:-1]),
        ("empty code", ""),
    ]:
        expect_refused(label, exchange_mobile_code(run, value, verifier), 401, MOBILE_INVALID_CODE)
    ok("unknown, malformed or session-token codes -> 401 Invalid or expired sign-in code")

    expect_refused("exchange without code", post_mobile_exchange(run, "{}"), 400, "Missing required field: code")
    expect_refused("exchange with a numeric verifier", post_mobile_exchange(run, '{"code": "x", "code_verifier": 1}'),
                   400, "Invalid field code_verifier: expected string, got integer")
    expect_refused("exchange with invalid JSON", post_mobile_exchange(run, "{", "application/json; charset=utf-8"),
                   400, "Request body must be valid JSON")
    expect_refused("exchange as a form", post_mobile_exchange(run, "code=x", "application/x-www-form-urlencoded"),
                   415, "Unsupported media type")
    for method in ("GET", "PUT", "DELETE"):
        response = run.api(method, MOBILE_EXCHANGE)
        check(
            response.status == 405 and response.header("Allow") == "POST"
            and response.header("Cache-Control") == "no-store",
            f"{method} {MOBILE_EXCHANGE}: expected 405 allow POST no-store, got {response.status} {response.headers}",
        )
    ok(f"{MOBILE_EXCHANGE}: 400 missing code / bad verifier type / invalid JSON, 415, 405 allow POST, all no-store")


def scenarios(run):
    health = run.api("GET", "/health")
    check(health.status == 200, f"GET /health: {health.status}")
    log(
        f"Fake OpenID provider on {run.args.idp_bind}:{run.args.idp_port}, reached by the API at {run.idp.origin}; "
        f"run id {run.run_id}"
    )
    check_routes(run)
    # The admin session is used by later checks to look accounts up.
    check_admin_bootstrap(run)
    check_google(run)
    check_no_password(run)
    check_apple_linking(run)
    check_private_relay(run)
    check_unverified(run)
    check_replay_and_tampering(run)
    check_key_rotation(run)
    check_identities(run)
    check_dev_session(run)
    check_demo_login(run)
    check_static_ui(run)
    check_mobile_handoff(run)
    for name, provider in run.idp.providers.items():
        check(not provider.token_failures, f"{name} token endpoint failures: {provider.token_failures}")
    log("All Sign in with Google / Apple checks passed.")


def load_apple_key(args):
    if args.apple_private_key_file:
        with open(args.apple_private_key_file, encoding="utf-8") as handle:
            return p256_scalar_from_pem(handle.read())
    if os.environ.get("APPLE_PRIVATE_KEY"):
        return p256_scalar_from_pem(os.environ["APPLE_PRIVATE_KEY"])
    raise CheckFailed("pass --apple-private-key-file (the key the API's APPLE_PRIVATE_KEY holds)")


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--base-url", default="http://localhost:8080")
    parser.add_argument("--public-base-url", help="the API's PUBLIC_BASE_URL (default: --base-url)")
    parser.add_argument("--idp-host", default="host.docker.internal", help="host the API reaches the fake provider at")
    parser.add_argument("--idp-port", type=int, default=19090)
    parser.add_argument("--idp-bind", default="0.0.0.0")
    parser.add_argument("--google-client-id", default=os.environ.get("GOOGLE_CLIENT_ID") or DEFAULT_GOOGLE_CLIENT_ID)
    parser.add_argument(
        "--google-client-secret", default=os.environ.get("GOOGLE_CLIENT_SECRET") or DEFAULT_GOOGLE_CLIENT_SECRET
    )
    parser.add_argument("--apple-client-id", default=os.environ.get("APPLE_CLIENT_ID") or DEFAULT_APPLE_CLIENT_ID)
    parser.add_argument("--apple-team-id", default=os.environ.get("APPLE_TEAM_ID") or DEFAULT_APPLE_TEAM_ID)
    parser.add_argument("--apple-key-id", default=os.environ.get("APPLE_KEY_ID") or DEFAULT_APPLE_KEY_ID)
    parser.add_argument("--apple-private-key-file")
    parser.add_argument("--admin-email", default=DEFAULT_ADMIN_EMAIL, help="an email listed in ADMIN_EMAILS")
    parser.add_argument(
        "--write-apple-key",
        metavar="PATH",
        help="write a fresh P-256 PKCS #8 PEM (a throwaway Sign in with Apple .p8 key) to PATH and exit",
    )
    args = parser.parse_args()

    if args.write_apple_key:
        scalar = secrets.randbelow(P256_N - 1) + 1
        with open(args.write_apple_key, "w", encoding="utf-8") as handle:
            handle.write(p256_private_key_pem(scalar))
        log(f"Wrote a throwaway P-256 Sign in with Apple key to {args.write_apple_key}")
        return 0

    try:
        apple_public = p256_multiply(load_apple_key(args), P256_G)
        log("Generating the fake provider's RSA-2048 key ...")
        first_key = RsaKey("verify-oauth-" + secrets.token_hex(4))
        idp = FakeIdp(args.idp_bind, args.idp_port, args.idp_host, args, apple_public, first_key)
        idp.start()
        try:
            scenarios(Run(args, idp))
        finally:
            idp.stop()
    except CheckFailed as error:
        log(f"FAIL: {error}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
