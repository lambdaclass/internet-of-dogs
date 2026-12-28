#!/usr/bin/env python3
"""End-to-end check of external alert delivery: Web Push, signed webhooks and mobile push.

Starts a fake receiver (http.server.ThreadingHTTPServer on an ephemeral
port), registers webhooks and Web Push subscriptions that point at it, raises
alerts by uploading low-battery telemetry, and checks what the receiver got
and what GET /api/v1/deliveries reports. Run it against a stack started with
short retry settings and the development sign-in (the owners are created
through POST /api/v1/auth/dev-session):

    DEV_AUTH_ENABLED=true \\
    DELIVERY_RETRY_BASE_MS=150 DELIVERY_POLL_MS=100 DELIVERY_MAX_ATTEMPTS=3 \\
        docker compose up --build -d --wait
    python3 scripts/verify_deliveries.py --base-url http://localhost:8080 \\
        --receiver-host host.docker.internal

Add EXPO_PUSH_URL=http://host.docker.internal:19099/--/api/v2/push/send (and
optionally EXPO_ACCESS_TOKEN) to the stack's environment and pass
--expo-port 19099 (and --expo-access-token) to check mobile push delivery too.

The API runs in a container, so it reaches the receiver on the Docker host as
host.docker.internal (docker-compose.yml maps it to the host gateway, which
also works on Linux). Use --receiver-host 127.0.0.1 for an API running
directly on this machine. The receiver uses http://, which the API accepts
unless ALLOW_INSECURE_DELIVERY_URLS=false (the production default).

Owner A has a webhook and a push subscription, and Owner B another of each.
One alert per owner fans out to both of that owner's targets, with the alert
id as the idempotency key on every attempt of every channel.

1. Webhook retries and HMAC-SHA256: Owner A's webhook answers 500, then 429
   with Retry-After: 0, then 200. Every attempt carries a valid
   X-Internet-Of-Dogs-Signature (HMAC-SHA256 of "<timestamp>.<body>" with the
   secret returned at creation), a fresh timestamp, the same body, and
   X-Internet-Of-Dogs-Delivery-Id equal to the alert id. The receiver
   processes the alert exactly once, and the delivery ends "delivered" after
   3 attempts.
2. Web Push retries, VAPID and RFC 8291: Owner A's push endpoint answers 503,
   then 201. Every attempt carries Authorization: vapid t=<JWT>, k=<key>
   with k equal to GET /api/v1/push/vapid-public-key and an ES256 JWT whose
   signature verifies and whose aud, sub and exp are right;
   Content-Encoding: aes128gcm with a well-formed 86-byte header (rs 4096,
   idlen 65, a P-256 sender key, a fresh salt and key per attempt); a TTL;
   a Topic of at most 32 characters; and X-Internet-Of-Dogs-Delivery-Id equal
   to the alert id. The receiver processes the alert exactly once, and the
   delivery ends "delivered" after 2 attempts.
3. Dead letter: Owner B's webhook always answers 500; the delivery ends
   "dead_letter" after DELIVERY_MAX_ATTEMPTS (3) attempts with
   last_status_code 500.
4. Gone subscriptions: Owner B's push endpoint answers 410 Gone; the delivery
   is dead lettered after 1 attempt and the subscription is deleted.
5. Tenant isolation: each owner gets 404 for the other's webhooks and push
   subscriptions (PATCH, rotate-secret, DELETE) and never sees the other's
   webhooks, subscriptions or deliveries. Webhook listings never include the
   secret; rotating it returns a new one once; deleting works once.
6. Mobile push through Expo (only with --expo-port): a fake Expo Push API
   listens on that fixed port, and the API must have been started with
   EXPO_PUSH_URL pointing at it (and EXPO_ACCESS_TOKEN matching
   --expo-access-token, if given). Owners C, D, E and F each register one Expo
   push token and raise an alert, which enqueues one mobile_push delivery.
   Every message is a POST of Expo JSON (to, title, body, data with the
   alert id, sound, priority, channelId) with Accept: application/json, the
   Bearer access token and X-Internet-Of-Dogs-Delivery-Id. C's token gets a
   MessageRateExceeded ticket, then ok: delivered after 2 attempts. D's gets
   DeviceNotRegistered: dead letter after 1 attempt and the token is deleted.
   E's answers 503 with Retry-After: 2 and is deleted through the API before
   the retry: the delivery is dead lettered without another attempt. (One
   message only: the backend must not let OTP's httpc wait and resend a 503
   that has a Retry-After by itself.) F's is answered the same, and Owner G
   registers F's token before the retry (somebody else signed in on that
   phone): F's waiting alert is dead lettered, a new one is not sent, and the
   phone gets neither.
7. Mobile push token API: 400 for invalid platforms, providers, tokens and
   bodies; 201 on registration, and again (same id, new platform and label)
   when the same token is registered again; tokens are trimmed and listed
   oldest first; another owner gets 404 on DELETE and never sees them;
   DELETE is 204, then 404. A token belongs to one owner: when Owner B
   registers Owner A's, it moves to B, and A no longer lists it and cannot
   delete it; A registering it again takes it back.

Every run signs in fresh owners (unique emails), so it can be repeated against the same
database. Uses only the Python 3 standard library (3.9+). Exits 0 when every
check passes and 1 on the first failure.
"""

import argparse
import base64
import hashlib
import hmac
import ipaddress
import json
import secrets
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

DEFAULT_SUBJECT = "mailto:alerts@internet-of-dogs.local"
# RFC 8292: push services may reject tokens valid for more than 24 hours.
MAX_JWT_LIFETIME_S = 24 * 3600
# Webhook receivers should reject stale timestamps; so does this one.
MAX_TIMESTAMP_SKEW_S = 300
WEBHOOK_SECRET_LENGTH = len("whsec_") + 64
# RFC 8291 aes128gcm header: salt (16) || rs (4) || idlen (1) || key (65).
PUSH_HEADER_SIZE = 86
PUSH_RECORD_SIZE = 4096
GCM_TAG_SIZE = 16
# Battery at or below 20 % raises low_battery on a fresh collar.
LOW_BATTERY_PCT = 15


class CheckFailed(Exception):
    """Raised when an expectation about the API or the receiver is not met."""


def check(condition, message):
    if not condition:
        raise CheckFailed(message)


def log(message):
    print(message, flush=True)


def ok(message):
    log(f"  ok: {message}")


def b64url_encode(raw):
    return base64.urlsafe_b64encode(raw).rstrip(b"=").decode("ascii")


def b64url_decode(text):
    if any(char in text for char in "+/= \t\r\n"):
        raise ValueError("not unpadded base64url")
    return base64.urlsafe_b64decode(text + "=" * (-len(text) % 4))


# P-256 (NIST curve secp256r1) in pure Python ---------------------------------
#
# Just enough to make a browser-like subscription key and to verify the ES256
# VAPID signatures. Affine coordinates and Python integers: slow by crypto
# standards, a few milliseconds per operation, which is plenty here.

P256_P = 2**256 - 2**224 + 2**192 + 2**96 - 1
P256_A = P256_P - 3
P256_B = 0x5AC635D8AA3A93E7B3EBBD55769886BC651D06B0CC53B0F63BCE3C3E27D2604B
P256_N = 0xFFFFFFFF00000000FFFFFFFFFFFFFFFFBCE6FAADA7179E84F3B9CAC2FC632551
P256_G = (
    0x6B17D1F2E12C4247F8BCE6E563A440F277037D812DEB33A0F4A13945D898C296,
    0x4FE342E2FE1A7F9B8EE7EB4A7C0F9E162BCE33576B315ECECBB6406837BF51F5,
)


def p256_on_curve(point):
    x, y = point
    return 0 <= x < P256_P and 0 <= y < P256_P and (y * y - (x * x * x + P256_A * x + P256_B)) % P256_P == 0


def p256_add(first, second):
    if first is None:
        return second
    if second is None:
        return first
    x1, y1 = first
    x2, y2 = second
    if x1 == x2:
        if (y1 + y2) % P256_P == 0:
            return None
        slope = (3 * x1 * x1 + P256_A) * pow(2 * y1, -1, P256_P) % P256_P
    else:
        slope = (y2 - y1) * pow(x2 - x1, -1, P256_P) % P256_P
    x3 = (slope * slope - x1 - x2) % P256_P
    return x3, (slope * (x1 - x3) - y1) % P256_P


def p256_multiply(scalar, point):
    result = None
    while scalar:
        if scalar & 1:
            result = p256_add(result, point)
        point = p256_add(point, point)
        scalar >>= 1
    return result


def p256_encode(point):
    """The 65-byte uncompressed encoding (0x04 || X || Y)."""
    return b"\x04" + point[0].to_bytes(32, "big") + point[1].to_bytes(32, "big")


def p256_decode(raw):
    """An uncompressed point that lies on the curve, or ValueError."""
    if len(raw) != 65 or raw[0] != 4:
        raise ValueError("not a 65-byte uncompressed P-256 point")
    point = (int.from_bytes(raw[1:33], "big"), int.from_bytes(raw[33:], "big"))
    if not p256_on_curve(point):
        raise ValueError("point is not on the P-256 curve")
    return point


def p256_new_public_key():
    """A browser-like subscription key: the public point of a random scalar.
    The private key is thrown away; this receiver never decrypts."""
    scalar = secrets.randbelow(P256_N - 1) + 1
    return p256_encode(p256_multiply(scalar, P256_G))


def es256_verify(message, signature, public_point):
    """Verify a JWS ES256 signature (64-byte R || S, RFC 7515 section 3.4)."""
    if len(signature) != 64:
        return False
    r = int.from_bytes(signature[:32], "big")
    s = int.from_bytes(signature[32:], "big")
    if not (1 <= r < P256_N and 1 <= s < P256_N):
        return False
    digest = int.from_bytes(hashlib.sha256(message).digest(), "big")
    w = pow(s, -1, P256_N)
    point = p256_add(
        p256_multiply(digest * w % P256_N, P256_G),
        p256_multiply(r * w % P256_N, public_point),
    )
    return point is not None and point[0] % P256_N == r


# Fake receiver ----------------------------------------------------------------------


class Attempt:
    """One request the receiver got."""

    def __init__(self, received_at, delivery_id, status, errors, headers, body):
        self.received_at = received_at
        self.delivery_id = delivery_id
        self.status = status
        # Why the request failed validation; empty when it passed.
        self.errors = errors
        self.headers = headers
        self.body = body


class Endpoint:
    """A receiver URL with scripted responses.

    `script` lists the (status, headers) answered to the successive attempts
    of each delivery id; `default` is answered once it runs out. Like a
    well-behaved receiver, an endpoint processes each delivery id at most
    once: a 2xx retry of an id it already processed is acknowledged without
    processing it again."""

    def __init__(self, kind, path, script, default):
        self.kind = kind  # "webhook" or "push"
        self.path = path
        self.script = script
        self.default = default
        # Webhooks: the signing secret, set once the API returns it.
        self.secret = None
        self.attempts = []
        # Delivery ids in the order they were processed.
        self.processed = []
        # 2xx retries of already processed ids, acknowledged and ignored.
        self.duplicates = 0
        self._next_step = {}

    def attempts_for(self, delivery_id):
        return [attempt for attempt in self.attempts if attempt.delivery_id == delivery_id]


class Receiver:
    def __init__(self, bind_host, receiver_host):
        self.lock = threading.Lock()
        self.endpoints = {}
        self.unexpected = []
        # Set before any push message can arrive.
        self.vapid_public_key = None
        receiver = self

        class Handler(BaseHTTPRequestHandler):
            def do_POST(self):  # noqa: N802 (http.server naming)
                length = int(self.headers.get("Content-Length") or 0)
                body = self.rfile.read(length) if length else b""
                headers = {name.lower(): value for name, value in self.headers.items()}
                status, extra = receiver.handle(self.path, headers, body)
                self.send_response(status)
                for name, value in extra:
                    self.send_header(name, value)
                self.send_header("Content-Length", "0")
                self.end_headers()

            def do_GET(self):  # noqa: N802
                self.send_response(405)
                self.send_header("Content-Length", "0")
                self.end_headers()

            def log_message(self, *args):
                pass

        self.server = ThreadingHTTPServer((bind_host, 0), Handler)
        self.server.daemon_threads = True
        self.port = self.server.server_address[1]
        self.origin = f"http://{receiver_host}:{self.port}"
        self.run_id = secrets.token_hex(4)
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)

    def start(self):
        self.thread.start()

    def stop(self):
        self.server.shutdown()
        self.server.server_close()

    def endpoint(self, kind, name, script, default):
        path = f"/{self.run_id}/{kind}/{name}"
        endpoint = Endpoint(kind, path, script, default)
        with self.lock:
            self.endpoints[path] = endpoint
        return endpoint

    def url(self, endpoint):
        return self.origin + endpoint.path

    def attempt_count(self):
        with self.lock:
            return sum(len(endpoint.attempts) for endpoint in self.endpoints.values())

    def handle(self, path, headers, body):
        received_at = time.monotonic()
        with self.lock:
            endpoint = self.endpoints.get(path)
            if endpoint is None:
                self.unexpected.append(path)
                return 404, []
            delivery_id = headers.get("x-internet-of-dogs-delivery-id", "")
            if endpoint.kind == "webhook":
                errors = validate_webhook(endpoint.secret, delivery_id, headers, body)
            else:
                errors = validate_push(self.vapid_public_key, self.origin, delivery_id, headers, body)
            if errors:
                # A real receiver refuses what it cannot authenticate.
                status, extra = 401, []
            else:
                step = endpoint._next_step.get(delivery_id, 0)
                endpoint._next_step[delivery_id] = step + 1
                status, extra = endpoint.script[step] if step < len(endpoint.script) else endpoint.default
                if 200 <= status <= 299:
                    if delivery_id in endpoint.processed:
                        endpoint.duplicates += 1
                    else:
                        endpoint.processed.append(delivery_id)
            endpoint.attempts.append(Attempt(received_at, delivery_id, status, errors, headers, body))
            return status, extra


class ExpoToken:
    """A mobile push token registered with the API, and how the fake Expo
    Push API answers messages to it: `script` lists the (status, headers,
    JSON body) answered to its successive messages; `default` is answered
    once it runs out."""

    def __init__(self, token, script, default):
        self.token = token
        self.script = script
        self.default = default
        self.attempts = []


class ExpoReceiver:
    """A fake Expo Push API on a fixed port: the API's EXPO_PUSH_URL is set
    when the stack starts, before this script runs. Every message is
    validated (see validate_expo), then answered with the next scripted push
    ticket of its `to` token; an invalid one gets a 400."""

    def __init__(self, bind_host, port, path, access_token):
        self.lock = threading.Lock()
        self.path = path
        self.access_token = access_token
        self.tokens = {}
        self.unexpected = []
        receiver = self

        class Handler(BaseHTTPRequestHandler):
            def do_POST(self):  # noqa: N802 (http.server naming)
                length = int(self.headers.get("Content-Length") or 0)
                body = self.rfile.read(length) if length else b""
                headers = {name.lower(): value for name, value in self.headers.items()}
                status, extra, payload = receiver.handle(self.path, headers, body)
                self.send_response(status)
                for name, value in extra:
                    self.send_header(name, value)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(payload)))
                self.end_headers()
                self.wfile.write(payload)

            def log_message(self, *args):
                pass

        class Server(ThreadingHTTPServer):
            # A delivery batch opens several connections at once.
            request_queue_size = 64
            daemon_threads = True

        try:
            self.server = Server((bind_host, port), Handler)
        except OSError as error:
            raise CheckFailed(f"the fake Expo Push API cannot listen on {bind_host}:{port}: {error}")
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)

    def start(self):
        self.thread.start()

    def stop(self):
        self.server.shutdown()
        self.server.server_close()

    def register(self, token, script, default):
        entry = ExpoToken(token, script, default)
        with self.lock:
            self.tokens[token] = entry
        return entry

    def attempt_count(self):
        with self.lock:
            return sum(len(entry.attempts) for entry in self.tokens.values())

    def handle(self, path, headers, body):
        received_at = time.monotonic()
        with self.lock:
            message = decode(body)
            entry = self.tokens.get(message.get("to")) if isinstance(message, dict) else None
            if path != self.path or entry is None:
                self.unexpected.append(f"{path}: {body[:200]!r}")
                return 400, [], b'{"errors":[{"code":"VALIDATION_ERROR","message":"unexpected message"}]}'
            delivery_id = headers.get("x-internet-of-dogs-delivery-id", "")
            errors = validate_expo(self.access_token, delivery_id, headers, message)
            if errors:
                status, extra, ticket = 400, [], {"errors": [{"code": "VALIDATION_ERROR", "message": "; ".join(errors)}]}
            else:
                step = len(entry.attempts)
                status, extra, ticket = entry.script[step] if step < len(entry.script) else entry.default
            entry.attempts.append(Attempt(received_at, delivery_id, status, errors, headers, body))
            return status, extra, json.dumps(ticket).encode("utf-8")


EXPO_MESSAGE_FIELDS = ["to", "title", "body", "data", "sound", "priority", "channelId"]
EXPO_DATA_FIELDS = ["alert_id", "device_id", "safe_zone_id", "alert_type", "recorded_at"]


def expo_ticket_ok():
    return {"data": {"status": "ok", "id": f"ticket-{secrets.token_hex(8)}"}}


def expo_ticket_error(code):
    return {
        "data": {
            "status": "error",
            "message": f"{code} (verify_deliveries.py)",
            "details": {"error": code},
        }
    }


def validate_expo(access_token, delivery_id, headers, message):
    """What is wrong with a message to the Expo Push API; empty when it is
    what the API must send for a low-battery alert."""
    errors = []
    content_type = headers.get("content-type", "")
    if content_type.split(";")[0].strip() != "application/json":
        errors.append(f"Content-Type is {content_type!r}, not application/json")
    if headers.get("accept") != "application/json":
        errors.append(f"Accept is {headers.get('accept')!r}, not application/json")
    expected_authorization = f"Bearer {access_token}" if access_token else None
    if headers.get("authorization") != expected_authorization:
        errors.append(f"Authorization is {headers.get('authorization')!r}, expected {expected_authorization!r}")
    if list(message) != EXPO_MESSAGE_FIELDS:
        errors.append(f"the message fields are {list(message)}, expected {EXPO_MESSAGE_FIELDS}")
    data = message.get("data")
    if not isinstance(data, dict) or list(data) != EXPO_DATA_FIELDS:
        return errors + [f"data is {data!r}, expected an object with {EXPO_DATA_FIELDS}"]
    if not delivery_id or data["alert_id"] != delivery_id:
        errors.append(f"data.alert_id {data['alert_id']!r} is not X-Internet-Of-Dogs-Delivery-Id {delivery_id!r}")
    if data["alert_type"] != "low_battery" or data["safe_zone_id"] is not None or not data["device_id"]:
        errors.append(f"data does not describe a low_battery alert: {data}")
    expected = {"title": "Low battery", "sound": "default", "priority": "high", "channelId": "battery_alerts"}
    for field, value in expected.items():
        if message.get(field) != value:
            errors.append(f"{field} is {message.get(field)!r}, expected {value!r}")
    if not isinstance(message.get("body"), str) or "battery" not in message["body"]:
        errors.append(f"body is not the alert message: {message.get('body')!r}")
    return errors


def validate_webhook(secret, delivery_id, headers, body):
    """What is wrong with a webhook request; empty when it is authentic."""
    errors = []
    if secret is None:
        return ["the webhook secret is not known yet"]
    if not headers.get("content-type", "").startswith("application/json"):
        errors.append(f"Content-Type is {headers.get('content-type')!r}, not application/json")
    raw_timestamp = headers.get("x-internet-of-dogs-timestamp", "")
    signature = headers.get("x-internet-of-dogs-signature", "")
    try:
        timestamp = int(raw_timestamp)
    except ValueError:
        return errors + [f"X-Internet-Of-Dogs-Timestamp is not an integer: {raw_timestamp!r}"]
    if abs(time.time() - timestamp) > MAX_TIMESTAMP_SKEW_S:
        errors.append(f"X-Internet-Of-Dogs-Timestamp {timestamp} is more than {MAX_TIMESTAMP_SKEW_S} s off")
    expected = "sha256=" + hmac.new(
        secret.encode("utf-8"), f"{timestamp}.".encode("ascii") + body, hashlib.sha256
    ).hexdigest()
    if not hmac.compare_digest(expected, signature):
        errors.append(f"X-Internet-Of-Dogs-Signature {signature!r} does not verify")
    try:
        payload = json.loads(body)
    except ValueError:
        return errors + ["the body is not JSON"]
    if payload.get("event") != "alert":
        errors.append(f"event is {payload.get('event')!r}, not 'alert'")
    if not delivery_id or payload.get("delivery_id") != delivery_id:
        errors.append(f"payload delivery_id {payload.get('delivery_id')!r} != header {delivery_id!r}")
    if (payload.get("alert") or {}).get("id") != delivery_id:
        errors.append("alert.id differs from X-Internet-Of-Dogs-Delivery-Id")
    if headers.get("idempotency-key") != delivery_id:
        errors.append(f"Idempotency-Key {headers.get('idempotency-key')!r} != {delivery_id!r}")
    return errors


def validate_push(vapid_public_key, origin, delivery_id, headers, body):
    """What is wrong with a Web Push request (RFC 8030, 8291, 8292); empty
    when it is well formed and its VAPID token verifies."""
    errors = []
    if not delivery_id:
        errors.append("X-Internet-Of-Dogs-Delivery-Id is missing")
    # RFC 8292: Authorization: vapid t=<JWT>, k=<public key>.
    authorization = headers.get("authorization", "")
    params = {}
    if authorization.startswith("vapid "):
        for part in authorization[len("vapid "):].split(","):
            name, _, value = part.strip().partition("=")
            params[name] = value
    if "t" not in params or "k" not in params:
        errors.append(f"Authorization is not 'vapid t=..., k=...': {authorization!r}")
    else:
        if params["k"] != vapid_public_key:
            errors.append("the VAPID k parameter is not the API's VAPID public key")
        errors.extend(validate_vapid_jwt(params["t"], params["k"], origin))
    if headers.get("content-encoding") != "aes128gcm":
        errors.append(f"Content-Encoding is {headers.get('content-encoding')!r}, not aes128gcm")
    ttl = headers.get("ttl", "")
    if not ttl.isdigit():
        errors.append(f"TTL must be a non-negative integer, got {ttl!r}")
    # RFC 8030 section 5.4: at most 32 base64url characters.
    topic = headers.get("topic", "")
    if not (0 < len(topic) <= 32 and all(char.isalnum() or char in "-_" for char in topic)):
        errors.append(f"Topic {topic!r} is not 1 to 32 base64url characters")
    elif topic != delivery_id.replace("-", ""):
        errors.append(f"Topic {topic!r} is not the alert id without dashes")
    errors.extend(validate_aes128gcm(body))
    return errors


def validate_vapid_jwt(token, key, origin):
    errors = []
    try:
        header_b64, claims_b64, signature_b64 = token.split(".")
        header = json.loads(b64url_decode(header_b64))
        claims = json.loads(b64url_decode(claims_b64))
        signature = b64url_decode(signature_b64)
        public_point = p256_decode(b64url_decode(key))
    except ValueError as error:
        return [f"malformed VAPID JWT or key: {error}"]
    if header.get("alg") != "ES256" or header.get("typ") != "JWT":
        errors.append(f"JWT header is {header}, expected typ JWT and alg ES256")
    if not es256_verify(f"{header_b64}.{claims_b64}".encode("ascii"), signature, public_point):
        errors.append("the VAPID JWT ES256 signature does not verify with k")
    if claims.get("aud") != origin:
        errors.append(f"JWT aud {claims.get('aud')!r} is not the push endpoint's origin {origin!r}")
    subject = claims.get("sub", "")
    if not (isinstance(subject, str) and (subject.startswith("mailto:") or subject.startswith("https://"))):
        errors.append(f"JWT sub {subject!r} is not a mailto: or https:// contact")
    expires = claims.get("exp")
    now = time.time()
    if not isinstance(expires, int) or not (now < expires <= now + MAX_JWT_LIFETIME_S + 60):
        errors.append(f"JWT exp {expires!r} is not within the next 24 hours")
    return errors


def validate_aes128gcm(body):
    """The RFC 8188 header of a single-record RFC 8291 message."""
    if len(body) < PUSH_HEADER_SIZE + 1 + GCM_TAG_SIZE:
        return [f"the body is {len(body)} bytes, too short for an aes128gcm message"]
    errors = []
    record_size = int.from_bytes(body[16:20], "big")
    key_length = body[20]
    if record_size != PUSH_RECORD_SIZE:
        errors.append(f"rs is {record_size}, expected {PUSH_RECORD_SIZE}")
    if key_length != 65:
        errors.append(f"idlen is {key_length}, expected 65")
    try:
        p256_decode(body[21:PUSH_HEADER_SIZE])
    except ValueError as error:
        errors.append(f"the sender key id is not a P-256 public key: {error}")
    if len(body) - PUSH_HEADER_SIZE > record_size:
        errors.append("the message is longer than one record")
    return errors


def push_salt_and_key(attempt):
    return attempt.body[:16], attempt.body[21:PUSH_HEADER_SIZE]


# API client -------------------------------------------------------------------------


def decode(raw):
    if not raw:
        return None
    try:
        return json.loads(raw)
    except ValueError:
        return raw.decode("utf-8", "replace")


class Api:
    """JSON client; `token` is a pts_ owner session or a ptk_ collar token."""

    def __init__(self, base_url, token=None):
        self.base_url = base_url.rstrip("/")
        self.token = token

    def request(self, method, path, body=None, query=None, token=None):
        url = self.base_url + path
        if query:
            url += "?" + urllib.parse.urlencode(query)
        headers = {"Accept": "application/json"}
        bearer = token or self.token
        if bearer:
            headers["Authorization"] = f"Bearer {bearer}"
        data = None
        if body is not None:
            data = json.dumps(body).encode("utf-8")
            headers["Content-Type"] = "application/json"
        req = urllib.request.Request(url, data=data, method=method, headers=headers)
        try:
            with urllib.request.urlopen(req, timeout=15) as response:
                return response.status, decode(response.read())
        except urllib.error.HTTPError as error:
            return error.code, decode(error.read())
        except (urllib.error.URLError, OSError) as error:
            reason = getattr(error, "reason", error)
            raise CheckFailed(f"{method} {url} failed: {reason}") from error

    def expect(self, status, method, path, body=None, query=None, token=None):
        actual, payload = self.request(method, path, body=body, query=query, token=token)
        check(actual == status, f"{method} {path}: expected HTTP {status}, got {actual}: {payload}")
        return payload


class Owner:
    def __init__(self, label, api, owner_id):
        self.label = label
        self.api = api
        self.id = owner_id
        self.webhook = None
        self.subscription = None


def sign_in_owner(anon, label):
    """A fresh owner (a unique email) through the development sign-in."""
    suffix = secrets.token_hex(6)
    path = "/api/v1/auth/dev-session"
    body = {"email": f"deliveries-{label.lower()}-{suffix}@example.com", "display_name": f"Deliveries {label}"}
    status, payload = anon.request("POST", path, body=body)
    check(
        status != 404,
        f"POST {path} returned 404: development sign-in is off. Start the API with "
        "DEV_AUTH_ENABLED=true (development only; production refuses it).",
    )
    check(status == 200, f"POST {path}: expected HTTP 200, got {status}: {payload}")
    check(payload["owner"]["email"] == body["email"], f"POST {path}: unexpected owner: {payload}")
    return Owner(label, Api(anon.base_url, payload["session_token"]), payload["owner"]["id"])


def create_webhook(owner, receiver, endpoint):
    created = owner.api.expect(
        201, "POST", "/api/v1/webhooks", body={"name": f"{owner.label} {endpoint.path}", "url": receiver.url(endpoint)}
    )
    secret = created.get("secret", "")
    check(
        secret.startswith("whsec_") and len(secret) == WEBHOOK_SECRET_LENGTH,
        f"the created webhook's secret is not whsec_ + 64 hex digits: {created}",
    )
    check(created.get("active") is True, f"a new webhook must be active: {created}")
    endpoint.secret = secret
    owner.webhook = created
    return created


def create_subscription(owner, receiver, endpoint):
    p256dh = b64url_encode(p256_new_public_key())
    auth = b64url_encode(secrets.token_bytes(16))
    body = {
        "endpoint": receiver.url(endpoint),
        "expirationTime": None,
        "keys": {"p256dh": p256dh, "auth": auth},
        "user_agent": "verify_deliveries.py",
    }
    created = owner.api.expect(201, "POST", "/api/v1/push/subscriptions", body=body)
    check(
        created.get("endpoint") == body["endpoint"] and "keys" not in created and "p256dh" not in created,
        f"unexpected push subscription response: {created}",
    )
    owner.subscription = created
    return created


def raise_alert(owner):
    """Register a collar and upload a low-battery fix: exactly one
    low_battery alert, whose deliveries the same transaction enqueued."""
    device = owner.api.expect(
        201,
        "POST",
        "/api/v1/devices",
        body={"name": f"{owner.label} collar", "hardware_id": f"verify-deliveries-{secrets.token_hex(6)}"},
    )
    result = owner.api.expect(
        201,
        "POST",
        "/api/v1/telemetry",
        body={
            "device_id": device["id"],
            "latitude": -34.6037,
            "longitude": -58.3816,
            "battery_pct": LOW_BATTERY_PCT,
        },
        token=device["device_token"],
    )
    alerts = result.get("alerts_triggered", [])
    check(
        len(alerts) == 1 and alerts[0].get("alert_type") == "low_battery",
        f"expected one low_battery alert, got {alerts}",
    )
    return alerts[0]["id"]


def list_deliveries(owner, **query):
    return owner.api.expect(200, "GET", "/api/v1/deliveries", query=query)["deliveries"]


def wait_until_final(owner, alert_id, expected, timeout):
    """Poll the alert's deliveries until all `expected` are final."""
    deadline = time.monotonic() + timeout
    while True:
        deliveries = list_deliveries(owner, alert_id=alert_id)
        if len(deliveries) == expected and all(d["status"] != "pending" for d in deliveries):
            return {d["channel"]: d for d in deliveries}
        if time.monotonic() > deadline:
            raise CheckFailed(
                f"{owner.label}'s deliveries for alert {alert_id} are not final after {timeout:.0f} s: "
                f"{json.dumps(deliveries, indent=2)}"
            )
        time.sleep(0.1)


def expect_delivery(found, *, channel, alert_id, target_id, status, attempts, last_status_code):
    label = f"{channel} delivery of alert {alert_id}"
    check(found["alert_id"] == alert_id, f"{label}: alert_id is {found['alert_id']}")
    check(found["idempotency_key"] == alert_id, f"{label}: idempotency_key {found['idempotency_key']!r} != alert id")
    check(found["target_id"] == target_id, f"{label}: target_id {found['target_id']} != {target_id}")
    check(
        found["status"] == status and found["attempts"] == attempts and found["last_status_code"] == last_status_code,
        f"{label}: expected status {status}, {attempts} attempt(s), last_status_code {last_status_code}; got {found}",
    )
    check(found["next_attempt_at"] is None, f"{label}: a final delivery has no next_attempt_at: {found}")
    if status == "delivered":
        check(
            found["delivered_at"] is not None and found["dead_lettered_at"] is None and found["last_error"] is None,
            f"{label}: delivered_at must be set, dead_lettered_at and last_error null: {found}",
        )
    else:
        check(
            found["dead_lettered_at"] is not None and found["delivered_at"] is None and found["last_error"],
            f"{label}: dead_lettered_at and last_error must be set, delivered_at null: {found}",
        )


def expect_attempts(endpoint, alert_id, statuses, min_gaps_s=()):
    """The endpoint got exactly these attempts for the alert, all valid and
    carrying the alert id, spaced at least `min_gaps_s` apart."""
    attempts = endpoint.attempts_for(alert_id)
    others = [attempt.delivery_id for attempt in endpoint.attempts if attempt.delivery_id != alert_id]
    check(not others, f"{endpoint.path} got requests for other delivery ids: {others}")
    for index, attempt in enumerate(attempts, start=1):
        check(not attempt.errors, f"{endpoint.path} attempt {index} failed validation: {attempt.errors}")
    got = [attempt.status for attempt in attempts]
    check(got == statuses, f"{endpoint.path}: expected attempts answered {statuses}, got {got}")
    for index, minimum in enumerate(min_gaps_s):
        gap = attempts[index + 1].received_at - attempts[index].received_at
        check(gap >= minimum, f"{endpoint.path}: retry {index + 1} came {gap * 1000:.0f} ms later, before its backoff")
    return attempts


# Scenarios --------------------------------------------------------------------------


def run(args):
    base_url = args.base_url.rstrip("/")
    bind = args.bind or default_bind(args.receiver_host)
    receiver = Receiver(bind, args.receiver_host)
    expo = None
    if args.expo_port:
        expo = ExpoReceiver(bind, args.expo_port, args.expo_path, args.expo_access_token)
        expo.start()
    receiver.start()
    try:
        scenarios(args, base_url, receiver, expo)
    finally:
        receiver.stop()
        if expo is not None:
            expo.stop()


def default_bind(receiver_host):
    """Loopback when the API reaches the receiver on loopback; otherwise
    every interface, since host.docker.internal arrives over the Docker
    bridge. The receiver is IPv4 only."""
    if receiver_host == "localhost":
        return "127.0.0.1"
    try:
        address = ipaddress.ip_address(receiver_host)
    except ValueError:
        return "0.0.0.0"
    return receiver_host if address.version == 4 and address.is_loopback else "0.0.0.0"


def scenarios(args, base_url, receiver, expo):
    retry_base_s = args.retry_base_ms / 1000.0
    # The receiver's clock measures the gaps; allow for rounding.
    first_gap, second_gap = retry_base_s * 0.9, 2 * retry_base_s * 0.9
    anon = Api(base_url)
    health = anon.expect(200, "GET", "/health")
    check(health.get("status") == "ok", f"unexpected /health payload: {health}")
    log(f"Fake receiver listening on {args.bind or default_bind(args.receiver_host)}:{receiver.port}, "
        f"reached by the API at {receiver.origin}")

    status, _ = anon.request("GET", "/api/v1/deliveries")
    check(status == 401, f"unauthenticated GET /api/v1/deliveries: expected 401, got {status}")

    owner_a = sign_in_owner(anon, "A")
    owner_b = sign_in_owner(anon, "B")
    log(f"Signed in Owner A ({owner_a.id}) and Owner B ({owner_b.id}) through POST /api/v1/auth/dev-session")

    vapid = owner_a.api.expect(200, "GET", "/api/v1/push/vapid-public-key")
    vapid_key = vapid.get("public_key", "")
    try:
        p256_decode(b64url_decode(vapid_key))
    except ValueError as error:
        raise CheckFailed(f"the VAPID public key is not a base64url P-256 point: {vapid_key!r} ({error})")
    check(
        owner_b.api.expect(200, "GET", "/api/v1/push/vapid-public-key") == vapid,
        "both owners must get the same VAPID public key",
    )
    receiver.vapid_public_key = vapid_key
    ok("GET /api/v1/push/vapid-public-key returns a 65-byte P-256 point")

    hook_retry = receiver.endpoint("webhook", "retry", [(500, []), (429, [("Retry-After", "0")]), (200, [])], (200, []))
    push_retry = receiver.endpoint("push", "retry", [(503, []), (201, [])], (201, []))
    hook_down = receiver.endpoint("webhook", "always-500", [], (500, []))
    push_gone = receiver.endpoint("push", "gone", [], (410, []))

    create_webhook(owner_a, receiver, hook_retry)
    create_subscription(owner_a, receiver, push_retry)
    create_webhook(owner_b, receiver, hook_down)
    create_subscription(owner_b, receiver, push_gone)
    ok("each owner registered a webhook (secret returned once) and a push subscription")

    alert_a = raise_alert(owner_a)
    queued = list_deliveries(owner_a, alert_id=alert_a)
    check(
        sorted(d["channel"] for d in queued) == ["web_push", "webhook"],
        f"the upload must enqueue one webhook and one web_push delivery with the alert: {queued}",
    )
    ok(f"Owner A's alert {alert_a} was stored with one webhook and one web_push delivery")
    alert_b = raise_alert(owner_b)
    ok(f"Owner B's alert {alert_b} raised")

    final_a = wait_until_final(owner_a, alert_a, 2, args.timeout)
    final_b = wait_until_final(owner_b, alert_b, 2, args.timeout)
    # Give the worker several polls to (wrongly) send anything else.
    attempts_seen = receiver.attempt_count()
    time.sleep(args.settle)
    check(
        receiver.attempt_count() == attempts_seen,
        "the receiver got more requests after every delivery was final",
    )
    check(not receiver.unexpected, f"requests to unknown receiver paths: {receiver.unexpected}")

    log("1. Webhook: 500 -> 429 (Retry-After: 0) -> 200, HMAC-SHA256, exactly once")
    attempts = expect_attempts(hook_retry, alert_a, [500, 429, 200], [first_gap, second_gap])
    ok("3 attempts, each with a valid X-Internet-Of-Dogs-Signature over a fresh X-Internet-Of-Dogs-Timestamp")
    check(len({attempt.body for attempt in attempts}) == 1, "the webhook body changed between retries")
    ok(f"every attempt carried X-Internet-Of-Dogs-Delivery-Id = Idempotency-Key = {alert_a} and the same body")
    check(
        hook_retry.processed == [alert_a] and hook_retry.duplicates == 0,
        f"the receiver must process the alert exactly once, processed {hook_retry.processed}",
    )
    ok("the receiver processed the alert exactly once")
    max_attempts = final_a["webhook"]["max_attempts"]
    check(
        max_attempts == args.max_attempts,
        f"deliveries allow {max_attempts} attempts; start the API with DELIVERY_MAX_ATTEMPTS={args.max_attempts}",
    )
    expect_delivery(
        final_a["webhook"], channel="webhook", alert_id=alert_a, target_id=owner_a.webhook["id"],
        status="delivered", attempts=3, last_status_code=200,
    )
    ok("GET /api/v1/deliveries: webhook delivery delivered after 3 attempts, last_status_code 200")

    log("2. Web Push: 503 -> 201, VAPID ES256 + RFC 8291 aes128gcm, exactly once")
    attempts = expect_attempts(push_retry, alert_a, [503, 201], [first_gap])
    ok("2 attempts with Authorization: vapid t=<ES256 JWT verified with k>, k = the VAPID public key")
    ok(f"JWT aud = {receiver.origin}, sub mailto:/https:, exp within 24 h; Content-Encoding: aes128gcm, TTL")
    ok("86-byte aes128gcm header: rs 4096, idlen 65, a P-256 sender key, ciphertext + 16-byte tag in one record")
    salts_and_keys = [push_salt_and_key(attempt) for attempt in attempts]
    check(
        len({salt for salt, _ in salts_and_keys}) == len(attempts)
        and len({key for _, key in salts_and_keys}) == len(attempts),
        "every push attempt must use a fresh salt and sender key",
    )
    ok("every attempt used a fresh salt and sender key")
    topics = {attempt.headers.get("topic") for attempt in attempts}
    ok(f"Topic {topics.pop()} (32 hex digits) and X-Internet-Of-Dogs-Delivery-Id = {alert_a} on every attempt")
    check(
        push_retry.processed == [alert_a] and push_retry.duplicates == 0,
        f"the push receiver must process the alert exactly once, processed {push_retry.processed}",
    )
    ok("the push receiver processed the alert exactly once")
    expect_delivery(
        final_a["web_push"], channel="web_push", alert_id=alert_a, target_id=owner_a.subscription["id"],
        status="delivered", attempts=2, last_status_code=201,
    )
    ok("GET /api/v1/deliveries: web_push delivery delivered after 2 attempts, last_status_code 201")

    log(f"3. Webhook always 500: dead letter after {args.max_attempts} attempts")
    expect_attempts(hook_down, alert_b, [500] * args.max_attempts, [first_gap, second_gap][: args.max_attempts - 1])
    check(hook_down.processed == [], "an endpoint that always fails processed nothing")
    expect_delivery(
        final_b["webhook"], channel="webhook", alert_id=alert_b, target_id=owner_b.webhook["id"],
        status="dead_letter", attempts=args.max_attempts, last_status_code=500,
    )
    ok(f"dead_letter after {args.max_attempts} signed attempts, last_status_code 500, dead_lettered_at set")

    log("4. Push subscription 410 Gone: dead letter after 1 attempt, subscription deleted")
    expect_attempts(push_gone, alert_b, [410])
    expect_delivery(
        final_b["web_push"], channel="web_push", alert_id=alert_b, target_id=owner_b.subscription["id"],
        status="dead_letter", attempts=1, last_status_code=410,
    )
    ok("dead_letter after 1 attempt, last_status_code 410")
    remaining = owner_b.api.expect(200, "GET", "/api/v1/push/subscriptions")["subscriptions"]
    check(remaining == [], f"the gone subscription must be deleted, Owner B still has {remaining}")
    ok("the subscription is no longer listed by GET /api/v1/push/subscriptions")

    log("5. Tenant isolation and owner endpoints")
    check_isolation(owner_b, owner_a, alert_a, has_subscription=True)
    check_isolation(owner_a, owner_b, alert_b, has_subscription=False)
    check_owner_endpoints(owner_a)

    if expo is None:
        log("6. Mobile push through Expo: skipped (no --expo-port)")
    else:
        check_mobile_push(args, anon, expo, first_gap)
    check_mobile_token_api(owner_a, owner_b, anon)

    log("")
    log("All delivery checks passed.")


def register_mobile_token(owner, token, platform, device_label=None):
    body = {"platform": platform, "token": token}
    if device_label is not None:
        body["device_label"] = device_label
    created = owner.api.expect(201, "POST", "/api/v1/push/mobile-tokens", body=body)
    check(
        created.get("token") == token
        and created.get("platform") == platform
        and created.get("provider") == "expo"
        and created.get("device_label") == device_label
        and "owner_id" not in created,
        f"unexpected mobile push token response: {created}",
    )
    return created


def mobile_tokens(owner):
    return owner.api.expect(200, "GET", "/api/v1/push/mobile-tokens")["tokens"]


def check_mobile_push(args, anon, expo, first_gap):
    log("6. Mobile push through Expo: ok after MessageRateExceeded, DeviceNotRegistered, deleted and reassigned tokens")
    run_id = secrets.token_hex(6)
    owner_c = sign_in_owner(anon, "C")
    owner_d = sign_in_owner(anon, "D")
    owner_e = sign_in_owner(anon, "E")
    owner_f = sign_in_owner(anon, "F")
    owner_g = sign_in_owner(anon, "G")

    token_c = f"ExponentPushToken[verify-{run_id}-c]"
    token_d = f"ExpoPushToken[verify-{run_id}-d]"
    token_e = f"ExponentPushToken[verify-{run_id}-e]"
    token_f = f"ExponentPushToken[verify-{run_id}-f]"
    expo_c = expo.register(token_c, [(200, [], expo_ticket_error("MessageRateExceeded"))], (200, [], expo_ticket_ok()))
    expo_d = expo.register(token_d, [], (200, [], expo_ticket_error("DeviceNotRegistered")))
    # A 503 with a short Retry-After: left to itself, httpc would wait and
    # send the message a second time without the delivery worker knowing.
    retry_later = (503, [("Retry-After", "2")], {"errors": [{"code": "SERVICE_UNAVAILABLE", "message": "try later"}]})
    expo_e = expo.register(token_e, [], retry_later)
    expo_f = expo.register(token_f, [], retry_later)
    row_c = register_mobile_token(owner_c, token_c, "ios", "verify_deliveries.py C")
    row_d = register_mobile_token(owner_d, token_d, "android")
    row_e = register_mobile_token(owner_e, token_e, "android")
    row_f = register_mobile_token(owner_f, token_f, "ios", "Shared phone")
    ok("Owners C, D, E and F each registered an Expo push token (201)")

    alert_c = raise_alert(owner_c)
    queued = list_deliveries(owner_c, alert_id=alert_c)
    check(
        [(d["channel"], d["target_id"]) for d in queued] == [("mobile_push", row_c["id"])],
        f"the upload must enqueue exactly one mobile_push delivery to the token: {queued}",
    )
    ok(f"Owner C's alert {alert_c} was stored with one mobile_push delivery to the token")
    alert_d = raise_alert(owner_d)
    alert_e = raise_alert(owner_e)
    alert_f = raise_alert(owner_f)

    # E's and F's first messages are answered 503 with Retry-After: 2; delete
    # E's token, and register F's as Owner G, well before the retries are due.
    deadline = time.monotonic() + args.timeout
    while not (expo_e.attempts and expo_f.attempts):
        check(time.monotonic() < deadline, f"no message for Owner E's or F's token after {args.timeout:.0f} s")
        time.sleep(0.05)
    owner_e.api.expect(204, "DELETE", f"/api/v1/push/mobile-tokens/{row_e['id']}")
    moved = register_mobile_token(owner_g, token_f, "ios", "Shared phone")
    check(moved["id"] == row_f["id"], f"F's token must move to Owner G: {row_f} -> {moved}")
    unsent = list_deliveries(owner_f, alert_id=raise_alert(owner_f))
    check(unsent == [], f"an alert of Owner F after the move must not be sent to G's phone: {unsent}")

    final_c = wait_until_final(owner_c, alert_c, 1, args.timeout)["mobile_push"]
    final_d = wait_until_final(owner_d, alert_d, 1, args.timeout)["mobile_push"]
    final_e = wait_until_final(owner_e, alert_e, 1, args.timeout)["mobile_push"]
    final_f = wait_until_final(owner_f, alert_f, 1, args.timeout)["mobile_push"]
    attempts_seen = expo.attempt_count()
    time.sleep(args.settle)
    check(expo.attempt_count() == attempts_seen, "the fake Expo Push API got more messages after every delivery was final")
    check(not expo.unexpected, f"unexpected messages to the fake Expo Push API: {expo.unexpected}")

    for entry, alert_id, statuses in [
        (expo_c, alert_c, [200, 200]),
        (expo_d, alert_d, [200]),
        (expo_e, alert_e, [503]),
        (expo_f, alert_f, [503]),
    ]:
        for index, attempt in enumerate(entry.attempts, start=1):
            check(not attempt.errors, f"message {index} to {entry.token} failed validation: {attempt.errors}")
        check(
            [attempt.status for attempt in entry.attempts] == statuses
            and all(attempt.delivery_id == alert_id for attempt in entry.attempts),
            f"{entry.token}: expected messages answered {statuses} for alert {alert_id}, got "
            f"{[(attempt.status, attempt.delivery_id) for attempt in entry.attempts]}",
        )
    ok("every message: POST Expo JSON (to, title, body, data, sound, priority, channelId battery_alerts)")
    ok("Accept: application/json, " + ("the Bearer access token" if args.expo_access_token else "no Authorization")
       + ", X-Internet-Of-Dogs-Delivery-Id = data.alert_id = the alert id")

    gap = expo_c.attempts[1].received_at - expo_c.attempts[0].received_at
    check(gap >= first_gap, f"the retry after MessageRateExceeded came {gap * 1000:.0f} ms later, before its backoff")
    check(expo_c.attempts[0].body == expo_c.attempts[1].body, "the Expo message changed between retries")
    expect_delivery(
        final_c, channel="mobile_push", alert_id=alert_c, target_id=row_c["id"],
        status="delivered", attempts=2, last_status_code=200,
    )
    check([t["id"] for t in mobile_tokens(owner_c)] == [row_c["id"]], "Owner C's delivered token must stay registered")
    ok("C: MessageRateExceeded ticket retried after the backoff, then delivered (2 attempts, 200)")

    expect_delivery(
        final_d, channel="mobile_push", alert_id=alert_d, target_id=row_d["id"],
        status="dead_letter", attempts=1, last_status_code=200,
    )
    check("DeviceNotRegistered" in final_d["last_error"], f"D's last_error must name the Expo error: {final_d}")
    check(token_d not in final_d["last_error"], f"D's last_error must not repeat the token: {final_d}")
    check(mobile_tokens(owner_d) == [], "Owner D's unregistered token must be deleted")
    ok("D: DeviceNotRegistered ticket -> dead_letter after 1 attempt, and the token was deleted")

    expect_delivery(
        final_e, channel="mobile_push", alert_id=alert_e, target_id=row_e["id"],
        status="dead_letter", attempts=1, last_status_code=503,
    )
    check(
        final_e["last_error"] == "the mobile push token was deleted",
        f"E's delivery must be dead lettered because its token is gone: {final_e}",
    )
    ok("E: 503 (Retry-After: 2), token deleted before the retry -> dead_letter without another message")

    expect_delivery(
        final_f, channel="mobile_push", alert_id=alert_f, target_id=row_f["id"],
        status="dead_letter", attempts=1, last_status_code=503,
    )
    check(mobile_tokens(owner_f) == [] and mobile_tokens(owner_g) == [moved], "the token must be Owner G's alone")
    ok("F: Owner G registered the token before the retry -> dead_letter, no message about F's pets on G's phone")

    # Leave no token behind: later CI steps restart the API without the
    # fake Expo Push API.
    owner_c.api.expect(204, "DELETE", f"/api/v1/push/mobile-tokens/{row_c['id']}")
    owner_g.api.expect(204, "DELETE", f"/api/v1/push/mobile-tokens/{moved['id']}")


def check_mobile_token_api(owner_a, owner_b, anon):
    log("7. Mobile push token API: validation, re-registration, isolation, reassignment, DELETE")
    path = "/api/v1/push/mobile-tokens"
    status, _ = anon.request("GET", path)
    check(status == 401, f"unauthenticated GET {path}: expected 401, got {status}")

    token = f"ExponentPushToken[verify-{secrets.token_hex(6)}-a]"
    for body, message in [
        ({"platform": "ios"}, "Missing required field: token"),
        ({"token": token}, "Missing required field: platform"),
        ({"platform": "ios", "token": 42}, "Invalid field token: expected string, got integer"),
        ({"platform": "web", "token": token}, "platform must be one of: ios, android"),
        ({"platform": "ios", "token": token, "provider": "fcm"}, "provider must be one of: expo"),
        ({"platform": "ios", "token": "   "}, "token must not be empty"),
        ({"platform": "ios", "token": "ExponentPushToken[a b]"}, "token must not contain whitespace or control characters"),
        (
            {"platform": "ios", "token": "fcm-registration-token"},
            "token must be an Expo push token: ExponentPushToken[...] or ExpoPushToken[...]",
        ),
        ({"platform": "ios", "token": token, "device_label": "x" * 121}, "device_label must be at most 120 characters"),
        ([], "Request body must be a JSON object"),
    ]:
        payload = owner_a.api.expect(400, "POST", path, body=body)
        check(payload == {"error": message}, f"POST {path} {body}: expected 400 {message!r}, got {payload}")
    check(mobile_tokens(owner_a) == [], "an invalid registration must store nothing")
    ok("POST answers 400 with the first problem for bad platforms, providers, tokens, labels and bodies")

    first = register_mobile_token(owner_a, token, "ios", "CI iPhone")
    again = owner_a.api.expect(201, "POST", path, body={"platform": "android", "token": token, "provider": "expo", "device_label": " "})
    check(
        again["id"] == first["id"]
        and again["platform"] == "android"
        and again["device_label"] is None
        and again["created_at"] == first["created_at"]
        and again["updated_at"] >= first["updated_at"],
        f"registering the same token again must update its row: {first} -> {again}",
    )
    second_token = f"ExpoPushToken[verify-{secrets.token_hex(6)}-a2]"
    second = owner_a.api.expect(201, "POST", path, body={"platform": "ios", "token": f"  {second_token}\n"})
    check(second["token"] == second_token and second["id"] != first["id"], f"the token must be trimmed: {second}")
    listed = mobile_tokens(owner_a)
    check([t["id"] for t in listed] == [first["id"], second["id"]], f"tokens must be listed oldest first: {listed}")
    check(listed[0] == again, f"GET must return the updated token: {listed[0]} != {again}")
    ok("201 on registration and on re-registration (same id, new platform and label); trimmed; listed oldest first")

    owner_b.api.expect(404, "DELETE", f"{path}/{first['id']}")
    check(mobile_tokens(owner_b) == [], "Owner B must not see Owner A's tokens")
    ok("Owner B gets 404 on Owner A's token and never sees it")

    # Somebody else signs in on Owner A's phone after A's session expired.
    moved = register_mobile_token(owner_b, token, "ios", "B's phone now")
    check(moved["id"] == first["id"], f"the token's row must move to Owner B, not be copied: {first} -> {moved}")
    check(mobile_tokens(owner_b) == [moved], "Owner B must list the token it registered")
    check([t["id"] for t in mobile_tokens(owner_a)] == [second["id"]], "Owner A must lose the token B registered")
    owner_a.api.expect(404, "DELETE", f"{path}/{first['id']}")
    check(mobile_tokens(owner_b) == [moved], "Owner A must not be able to delete the token it lost")
    back = register_mobile_token(owner_a, token, "android")
    check(back["id"] == first["id"] and mobile_tokens(owner_b) == [], "registering it again must give the token back to A")
    ok("Owner B registers Owner A's token: it moves to B (same id), A no longer has it; A can take it back")

    payload = owner_a.api.expect(400, "DELETE", f"{path}/not-a-uuid")
    check(payload == {"error": "Token id must be a valid UUID"}, f"DELETE with a malformed id: {payload}")
    for row in (first, second):
        owner_a.api.expect(204, "DELETE", f"{path}/{row['id']}")
        owner_a.api.expect(404, "DELETE", f"{path}/{row['id']}")
    check(mobile_tokens(owner_a) == [], "the deleted tokens are still listed")
    ok("DELETE removes a token (204, then 404); a malformed id is 400")


def check_isolation(viewer, owner, alert_id, has_subscription):
    """`viewer` gets 404 for `owner`'s webhook and subscription and sees
    none of `owner`'s data; `owner`'s data is unchanged afterwards."""
    webhook_id = owner.webhook["id"]
    for method, path, body in [
        ("PATCH", f"/api/v1/webhooks/{webhook_id}", {"name": "hijacked"}),
        ("POST", f"/api/v1/webhooks/{webhook_id}/rotate-secret", None),
        ("DELETE", f"/api/v1/webhooks/{webhook_id}", None),
        ("DELETE", f"/api/v1/push/subscriptions/{owner.subscription['id']}", None),
    ]:
        viewer.api.expect(404, method, path, body=body)
    webhooks = viewer.api.expect(200, "GET", "/api/v1/webhooks")["webhooks"]
    subscriptions = viewer.api.expect(200, "GET", "/api/v1/push/subscriptions")["subscriptions"]
    check(webhook_id not in {w["id"] for w in webhooks}, f"{viewer.label} lists {owner.label}'s webhook")
    check(
        owner.subscription["id"] not in {s["id"] for s in subscriptions},
        f"{viewer.label} lists {owner.label}'s push subscription",
    )
    check(list_deliveries(viewer, alert_id=alert_id) == [], f"{viewer.label} sees {owner.label}'s deliveries")
    own = list_deliveries(viewer)
    check(
        all(d["alert_id"] != alert_id for d in own) and len(own) == 2,
        f"{viewer.label} must see exactly its own 2 deliveries, got {own}",
    )
    ok(f"Owner {viewer.label} gets 404 on Owner {owner.label}'s webhook and subscription and sees none of its data")

    listed = owner.api.expect(200, "GET", "/api/v1/webhooks")["webhooks"]
    check(
        [w["id"] for w in listed] == [webhook_id] and listed[0]["name"] == owner.webhook["name"],
        f"Owner {owner.label}'s webhook changed: {listed}",
    )
    check(all("secret" not in w for w in listed), f"GET /api/v1/webhooks leaked a secret: {listed}")
    subscriptions = owner.api.expect(200, "GET", "/api/v1/push/subscriptions")["subscriptions"]
    expected = [owner.subscription["id"]] if has_subscription else []
    check([s["id"] for s in subscriptions] == expected, f"Owner {owner.label}'s subscriptions: {subscriptions}")
    ok(f"Owner {owner.label}'s webhook is unchanged and listed without its secret")


def check_owner_endpoints(owner):
    webhook_id = owner.webhook["id"]
    renamed = owner.api.expect(200, "PATCH", f"/api/v1/webhooks/{webhook_id}", body={"name": "Renamed", "active": False})
    check(
        renamed["name"] == "Renamed" and renamed["active"] is False and "secret" not in renamed,
        f"PATCH /api/v1/webhooks/:id returned {renamed}",
    )
    rotated = owner.api.expect(200, "POST", f"/api/v1/webhooks/{webhook_id}/rotate-secret")
    check(
        rotated.get("secret", "").startswith("whsec_")
        and len(rotated["secret"]) == WEBHOOK_SECRET_LENGTH
        and rotated["secret"] != owner.webhook["secret"],
        f"rotate-secret must return a new whsec_ secret once: {rotated}",
    )
    ok("PATCH edits name/active without the secret; rotate-secret returns a new secret once")
    owner.api.expect(204, "DELETE", f"/api/v1/webhooks/{webhook_id}")
    owner.api.expect(404, "DELETE", f"/api/v1/webhooks/{webhook_id}")
    subscription_id = owner.subscription["id"]
    owner.api.expect(204, "DELETE", f"/api/v1/push/subscriptions/{subscription_id}")
    owner.api.expect(404, "DELETE", f"/api/v1/push/subscriptions/{subscription_id}")
    check(owner.api.expect(200, "GET", "/api/v1/webhooks")["webhooks"] == [], "the deleted webhook is still listed")
    check(
        owner.api.expect(200, "GET", "/api/v1/push/subscriptions")["subscriptions"] == [],
        "the deleted subscription is still listed",
    )
    ok("DELETE removes the webhook and the subscription (204, then 404)")


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--base-url", default="http://localhost:8080", help="API base URL")
    parser.add_argument(
        "--receiver-host",
        default="host.docker.internal",
        help="host name the API uses to reach this script's receiver (default: host.docker.internal)",
    )
    parser.add_argument(
        "--bind",
        help="address the receiver listens on (default: loopback for a loopback --receiver-host, else 0.0.0.0)",
    )
    parser.add_argument(
        "--max-attempts", type=int, default=3, help="the API's DELIVERY_MAX_ATTEMPTS (default: 3)"
    )
    parser.add_argument(
        "--retry-base-ms", type=int, default=150, help="the API's DELIVERY_RETRY_BASE_MS (default: 150)"
    )
    parser.add_argument(
        "--timeout", type=float, default=30.0, help="seconds to wait for deliveries to finish (default: 30)"
    )
    parser.add_argument(
        "--settle", type=float, default=1.0, help="seconds to watch for stray retries afterwards (default: 1)"
    )
    parser.add_argument(
        "--expo-port",
        type=int,
        default=0,
        help="port of the fake Expo Push API the API's EXPO_PUSH_URL points at (default: 0, skip scenario 6)",
    )
    parser.add_argument(
        "--expo-path",
        default="/--/api/v2/push/send",
        help="path of the API's EXPO_PUSH_URL (default: /--/api/v2/push/send)",
    )
    parser.add_argument(
        "--expo-access-token",
        help="the API's EXPO_ACCESS_TOKEN, expected as a Bearer token (default: none, no Authorization)",
    )
    args = parser.parse_args()
    if args.max_attempts < 3:
        parser.error("--max-attempts must be at least 3 (the webhook scenario needs 3 attempts)")
    try:
        run(args)
    except CheckFailed as error:
        print(f"FAILED: {error}", file=sys.stderr, flush=True)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
