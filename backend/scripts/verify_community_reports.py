#!/usr/bin/env python3
"""End-to-end check of the public Community Lost & Found
(/api/v1/community/reports, its photos, its WebSocket and its admin side).

Run it against a stack with the development sign-in on (it signs in to a few
accounts through POST /api/v1/auth/dev-session) and --admin-email listed in
ADMIN_EMAILS:

    DEV_AUTH_ENABLED=true ADMIN_EMAILS=ci-admin@example.com TRUSTED_PROXY_COUNT=1 \\
        docker compose up --build -d --wait
    python3 scripts/verify_community_reports.py --base-url http://localhost:8080 \\
        --admin-email ci-admin@example.com

Every persona sends an X-Forwarded-For address of its own. With
TRUSTED_PROXY_COUNT=1 those addresses are what the rate limits count by, so
the script can run any number of times. Without it the API (rightly) ignores
the header and every request counts for this machine, so the script passes
once per hour and API start.

1. Public reading. The feed, a report and the live WebSocket need no session;
   the private routes still do. Unsupported methods are 405.
2. Found report without an account, with a JPEG, a PNG and a WebP photo that
   carry EXIF (GPS included), XMP, IPTC, comments, iTXt/tEXt/zTXt chunks and
   trailing data. None of those bytes is served back, and the pixels are.
   Contact details are only in the report itself, never in the feed or in an
   event. The management token appears once.
3. Lost report without an account. No token and a wrong one are 403; the right
   one edits the report and marks it reunited, which takes it off the feed and
   hides its contact details.
4. A pet with a collar. It is not in the public feed until its owner reports it
   lost; then it is, at its exact position and with nothing about its owner or
   the device. Its owner alone can post a report linked to it, once. A Private
   pet stays out of the feed, and out of its own report. Marking the pet found
   closes the linked report.
5. Comments, sightings and links between a found and a lost report, with their
   events; markup in them is plain JSON text. Writes from another origin are
   403, with or without a cookie.
6. Flags count once per client. An admin lists the flagged reports and removes
   one: it is 404 for everyone, its photos too, with exactly one audit entry.
7. Too many reports from one address are 429 with retry-after.

It closes or removes every report it posts and deletes its pets. Uses only the
Python 3 standard library (3.9+) and the sibling simulate_collar.py. Exits 0
when every check passes and 1 on the first failure.
"""

import argparse
import base64
import json
import os
import random
import secrets
import struct
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
import zlib
from datetime import datetime, timezone

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from simulate_collar import CheckFailed, WebSocketListener, check, ws_url  # noqa: E402

REPORTS = "/api/v1/community/reports"
ADMIN_REPORTS = "/api/v1/admin/community-reports"
DEV_SESSION = "/api/v1/auth/dev-session"
SESSION_COOKIE = "pt_session"
# COMMUNITY_REPORTS_PER_HOUR of a stack that does not set it.
DEFAULT_REPORT_LIMIT = 10

SUMMARY_KEYS = {
    "id", "kind", "status", "pet_name", "size", "colors", "breed", "has_collar", "custody_state",
    "description", "latitude", "longitude", "location_note", "observed_at", "created_at", "updated_at",
    "expires_at", "linked_pet_id", "photos", "update_count",
}  # fmt: skip
DETAIL_KEYS = SUMMARY_KEYS | {"contact_name", "contact_info", "can_manage", "updates"}
LOST_PET_KEYS = {
    "pet_id", "name", "latitude", "longitude", "is_approximate", "approximate_radius_m", "recorded_at",
}  # fmt: skip

# What a leak of photo metadata would show.
SECRET = b"HOME-34.6037,-58.3816"
XSS = "<img src=x onerror=alert(1)><script>alert(2)</script>"

# Small real photos: a 16 x 16 JPEG and PNG and a 1 x 1 WebP (the same ones as
# test/support/photo_fixtures.ex).
JPEG = base64.b64decode(
    "/9j/4AAQSkZJRgABAQAASABIAAD/4QBMRXhpZgAATU0AKgAAAAgAAYdpAAQAAAABAAAAGgAAAAAAA6ABAAMAAAABAAEAAKACAAQA"
    "AAABAAAAEKADAAQAAAABAAAAEAAAAAD/7QA4UGhvdG9zaG9wIDMuMAA4QklNBAQAAAAAAAA4QklNBCUAAAAAABDUHYzZjwCyBOmA"
    "CZjs+EJ+/8AAEQgAEAAQAwEiAAIRAQMRAf/EAB8AAAEFAQEBAQEBAAAAAAAAAAABAgMEBQYHCAkKC//EALUQAAIBAwMCBAMFBQQE"
    "AAABfQECAwAEEQUSITFBBhNRYQcicRQygZGhCCNCscEVUtHwJDNicoIJChYXGBkaJSYnKCkqNDU2Nzg5OkNERUZHSElKU1RVVldY"
    "WVpjZGVmZ2hpanN0dXZ3eHl6g4SFhoeIiYqSk5SVlpeYmZqio6Slpqeoqaqys7S1tre4ubrCw8TFxsfIycrS09TV1tfY2drh4uPk"
    "5ebn6Onq8fLz9PX29/j5+v/EAB8BAAMBAQEBAQEBAQEAAAAAAAABAgMEBQYHCAkKC//EALURAAIBAgQEAwQHBQQEAAECdwABAgMR"
    "BAUhMQYSQVEHYXETIjKBCBRCkaGxwQkjM1LwFWJy0QoWJDThJfEXGBkaJicoKSo1Njc4OTpDREVGR0hJSlNUVVZXWFlaY2RlZmdo"
    "aWpzdHV2d3h5eoKDhIWGh4iJipKTlJWWl5iZmqKjpKWmp6ipqrKztLW2t7i5usLDxMXGx8jJytLT1NXW19jZ2uLj5OXm5+jp6vLz"
    "9PX29/j5+v/bAEMADw8PDw8PGg8PGiQaGhokMSQkJCQxPjExMTExPks+Pj4+Pj5LS0tLS0tLS1paWlpaWmlpaWlpdnZ2dnZ2dnZ2"
    "dv/bAEMBEhMTHhweNBwcNHtURVR7e3t7e3t7e3t7e3t7e3t7e3t7e3t7e3t7e3t7e3t7e3t7e3t7e3t7e3t7e3t7e3t7e//dAAQA"
    "Af/aAAwDAQACEQMRAD8A52G09q1IbT2rUhtPatSG09qqrigwGN2P/9k="
)
PNG = base64.b64decode(
    "iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAIAAACQkWg2AAABlklEQVR42hXRURVEIQhFUSMYgQhGMAIRiGCEE8EIRiACEYhABCLM"
    "G7/ZrMt1jMEcyGAN9kAHNjgDBnfwBj6IQQ5q0IMxJnMikzXZE53Y5EyY3Mmb+CQmOalJzw8IUxBhCVtQwYQjIFzhCS6EkEIJLR9Y"
    "zIUs1mIvdGGLs2BxF2/hi1jkoha9PrCZG9mszd7oxjZnw+Zu3sY3sclNbXp/QJmKKEvZiiqmHAXlKk9xJZRUSmn9gDENMZaxDTXM"
    "OAbGNZ7hRhhplNH2gcM8yGEd9kEPdjgHDvfwDn6IQx7q0OcD/wK/Sr4jv9hfkG/1N/x/Fx44BCQU9Pc94zIvclmXfdGLXc79j9/L"
    "u/glLnmpS98PPOZDHuuxH/qwx3n/5ffxHv6IRz7q0e8DznTEWc521DHn+D/KdZ7jTjjplNP+gWAGEqxgBxpYcOIf/AYv8CCCDCro"
    "+EAyE0lWshNNLDn5P/MmL/Ekkkwq6fxAMQspVrELLaw49S/lFq/wIoosquj6QDMbaVazG22sOf2v8Dav8SaabKrp5geIAnAQC3Nf"
    "wAAAAABJRU5ErkJggg=="
)
WEBP = base64.b64decode(
    "UklGRhoAAABXRUJQVlA4TA0AAAAvAAAAEAcQERGIiP4HAA=="
)

def log(message):
    print(message, flush=True)


def step(message):
    log(f"==> {message}")


def ok(message):
    log(f"    ok  {message}")


# Photos with the metadata a phone writes -------------------------------------------------


def exif():
    """A TIFF block with SECRET as its description and a GPS latitude."""
    text = SECRET + b"\0"
    gps_at = 38 + len(text)
    rationals_at = gps_at + 2 + 2 * 12 + 4
    return (
        b"MM" + struct.pack(">HIH", 42, 8, 2)
        + struct.pack(">HHII", 0x010E, 2, len(text), 38)
        + struct.pack(">HHII", 0x8825, 4, 1, gps_at)
        + struct.pack(">I", 0)
        + text
        + struct.pack(">H", 2)
        + struct.pack(">HHI4s", 0x0001, 2, 2, b"S\0\0\0")
        + struct.pack(">HHII", 0x0002, 5, 3, rationals_at)
        + struct.pack(">I", 0)
        + struct.pack(">6I", 34, 1, 36, 1, 13, 1)
    )  # fmt: skip


def tagged_jpeg():
    def segment(marker, body):
        return struct.pack(">BBH", 0xFF, marker, len(body) + 2) + body

    return (
        JPEG[:2]
        + segment(0xE1, b"Exif\0\0" + exif())
        + segment(0xE1, b"http://ns.adobe.com/xap/1.0/\0<x>" + SECRET + b"</x>")
        + segment(0xED, b"Photoshop 3.0\0" + SECRET)
        + segment(0xFE, SECRET)
        + JPEG[2:]
        + b"ftypmp42" + SECRET
    )  # fmt: skip


def png_chunk(kind, body):
    return struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body))


def tagged_png():
    return (
        PNG[:33]
        + png_chunk(b"eXIf", exif())
        + png_chunk(b"tEXt", b"Comment\0" + SECRET)
        + png_chunk(b"zTXt", b"Comment\0\0" + zlib.compress(SECRET))
        + png_chunk(b"iTXt", b"XML:com.adobe.xmp\0\0\0\0\0" + SECRET)
        + PNG[33:]
        + SECRET
    )


def tagged_webp():
    def chunk(kind, body):
        return kind + struct.pack("<I", len(body)) + body + b"\0" * (len(body) % 2)

    # The extended header announces EXIF and XMP on a 1 x 1 canvas.
    chunks = chunk(b"VP8X", b"\x0c" + b"\0" * 9) + WEBP[12:] + chunk(b"EXIF", exif()) + chunk(b"XMP ", SECRET)
    return b"RIFF" + struct.pack("<I", len(chunks) + 4) + b"WEBP" + chunks


def photo(content_type, data):
    return {"content_type": content_type, "data_base64": base64.b64encode(data).decode("ascii")}


def jpeg_markers(data):
    """The markers of the segments before the image data."""
    check(data[:2] == b"\xff\xd8" and data[-2:] == b"\xff\xd9", "the served JPEG must start and end like one")
    markers, at = [], 2
    while data[at + 1] != 0xDA:
        check(data[at] == 0xFF, f"the served JPEG has no marker at byte {at}")
        markers.append(data[at + 1])
        at += 2 + struct.unpack(">H", data[at + 2 : at + 4])[0]
    return markers


def png_chunks(data):
    """The chunk types of a PNG, checking every CRC."""
    check(data[:8] == PNG[:8], "the served PNG must start like one")
    kinds, at = [], 8
    while at < len(data):
        size = struct.unpack(">I", data[at : at + 4])[0]
        kind, body = data[at + 4 : at + 8], data[at + 8 : at + 8 + size]
        crc = struct.unpack(">I", data[at + 8 + size : at + 12 + size])[0]
        check(crc == zlib.crc32(kind + body), f"the served PNG has a bad CRC in {kind}")
        kinds.append(kind)
        at += 12 + size
    return kinds


# HTTP -----------------------------------------------------------------------------------


class Client:
    """One persona: an address, and a session if it has an account. Every JSON
    answer about reports must be cache-control: no-store."""

    def __init__(self, base_url, label, token=None):
        self.base_url = base_url.rstrip("/")
        self.label = label
        self.token = token
        # A random /64 of the documentation prefix: rate limits count IPv6 by /64.
        self.address = f"2001:db8:{random.randrange(0x10000):x}:{random.randrange(0x10000):x}::1"
        self.last_headers = {}
        self.last_body = b""

    def request(self, method, path, body=None, query=None, headers=None):
        url = self.base_url + path + (f"?{urllib.parse.urlencode(query)}" if query else "")
        all_headers = {"Accept": "application/json", "X-Forwarded-For": self.address}
        if self.token:
            all_headers["Authorization"] = f"Bearer {self.token}"
        data = None
        if body is not None:
            data = json.dumps(body).encode("utf-8")
            all_headers["Content-Type"] = "application/json"
        all_headers.update(headers or {})
        request = urllib.request.Request(url, data=data, method=method, headers=all_headers)
        try:
            with urllib.request.urlopen(request, timeout=20) as response:
                status, response_headers, payload = response.status, response.headers, response.read()
        except urllib.error.HTTPError as error:
            status, response_headers, payload = error.code, error.headers, error.read()
        except (urllib.error.URLError, OSError) as error:
            raise CheckFailed(f"{method} {url} failed: {getattr(error, 'reason', error)}") from error
        self.last_headers = {name.lower(): value for name, value in response_headers.items()}
        self.last_body = payload
        if not self.last_headers.get("content-type", "").startswith("application/json"):
            return status, payload
        if path.startswith((REPORTS, ADMIN_REPORTS)) and status not in (404, 405):
            check(
                self.last_headers.get("cache-control") == "no-store",
                f"{method} {path} -> {status} without cache-control: no-store",
            )
        return status, json.loads(payload) if payload else None

    def expect(self, status, method, path, **kwargs):
        actual, payload = self.request(method, path, **kwargs)
        check(
            actual != 429 or status == 429,
            f"{method} {path} ({self.label}) is rate limited: start the API with TRUSTED_PROXY_COUNT=1, "
            "or restart it, to run this script more than once per hour",
        )
        check(actual == status, f"{method} {path} ({self.label}): expected HTTP {status}, got {actual}: {payload}")
        return payload

    def expect_error(self, status, method, path, contains, **kwargs):
        payload = self.expect(status, method, path, **kwargs)
        check(contains in payload["error"], f"{method} {path}: expected an error with {contains!r}, got {payload}")


class Run:
    def __init__(self, args):
        self.args = args
        self.base_url = args.base_url
        self.id = secrets.token_hex(4)
        # Somewhere no other data of a demo database is.
        self.latitude = round(random.uniform(-60, -50), 5)
        self.longitude = round(random.uniform(-170, 170), 5)
        self.feed = None
        self.events = []
        # What no public answer or event may ever contain.
        self.private = []
        # (client, report id, management token) of what is left to close.
        self.open_reports = []
        self.devices = []

    def client(self, label, token=None):
        return Client(self.base_url, label, token)

    def sign_in(self, label, email=None):
        email = email or f"vcr-{self.id}-{label}@example.com"
        display_name = f"Private name of {label} {self.id}"
        status, payload = self.client(label).request(
            "POST", DEV_SESSION, body={"email": email, "display_name": display_name}
        )
        check(status == 200, f"dev-session for {email}: HTTP {status} (is DEV_AUTH_ENABLED=true?): {payload}")
        client = self.client(label, payload["session_token"])
        client.owner = payload["owner"]
        self.private += [email, display_name, payload["session_token"], payload["owner"]["id"]]
        return client

    def report_body(self, kind, offset=0.0, **fields):
        body = {
            "kind": kind,
            "size": "medium",
            "colors": f"Black and white {self.id}",
            "description": "Friendly, answers to its name.",
            "has_collar": "unknown",
            "latitude": self.latitude + offset,
            "longitude": self.longitude,
            "observed_at": iso(time.time() - 600),
            "contact_name": f"Ana {self.id}",
            "contact_info": f"+54 11 {random.randrange(10**7, 10**8)}",
        }
        if kind == "lost":
            body["pet_name"] = f"Luna {self.id}"
        body.update(fields)
        return body

    def post_report(self, client, body):
        created = client.expect(201, "POST", REPORTS, body=body)
        token = created.get("management_token")
        self.open_reports.append((client, created["report"]["id"], token))
        if token:
            self.private.append(token)
        return created["report"], token

    def nearby(self, client, **query):
        """The public feed around this run's location."""
        area = {"lat": self.latitude, "lng": self.longitude, "radius_m": 50_000}
        feed = client.expect(200, "GET", REPORTS, query={**area, **query})
        self.check_public(client.last_body, "the feed")
        for report in feed["reports"]:
            check(set(report) == SUMMARY_KEYS, f"unexpected fields in the feed: {sorted(set(report) ^ SUMMARY_KEYS)}")
        for pet in feed["lost_pets"]:
            check(set(pet) == LOST_PET_KEYS, f"unexpected fields of a lost pet: {sorted(set(pet) ^ LOST_PET_KEYS)}")
        return feed

    def check_public(self, raw, where):
        text = raw if isinstance(raw, str) else raw.decode("utf-8")
        for value in self.private:
            check(value not in text, f"{where} leaks {value!r}")

    def wait_event(self, kind, matches):
        """The next public event of this kind; every event on the way is checked for leaks."""
        deadline = time.monotonic() + 10
        while True:
            for index, event in enumerate(self.events):
                if event["type"] == kind and matches(event):
                    return self.events.pop(index)
            remaining = deadline - time.monotonic()
            check(remaining > 0, f"no {kind} event on the public WebSocket; got {[e['type'] for e in self.events]}")
            event = self.feed.next(timeout=remaining)
            self.check_public(json.dumps(event), f"a {event['type']} event")
            self.events.append(event)


def iso(epoch_s):
    return datetime.fromtimestamp(epoch_s, tz=timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def ids(rows, key="id"):
    return {row[key] for row in rows}


# Checks -----------------------------------------------------------------------------------


def check_public_reading(run, visitor):
    step("Anyone can read the Lost & Found; the rest of the API still needs a session")
    feed = run.nearby(visitor)
    check(feed == {"reports": [], "lost_pets": []}, f"nothing should be at the random test location: {feed}")
    for path in ("/api/v1/devices", "/api/v1/community/pets", "/api/v1/auth/me", ADMIN_REPORTS):
        visitor.expect(401, "GET", path)
    missing = f"{REPORTS}/{'0' * 8}-0000-4000-8000-{'0' * 12}"
    visitor.expect_error(404, "GET", missing, "Report not found")
    for method, path, allow in (
        ("DELETE", REPORTS, "GET, POST"),
        ("POST", missing, "GET, PATCH"),
        ("GET", f"{missing}/resolve", "POST"),
        ("GET", f"{missing}/updates", "POST"),
        ("GET", f"{missing}/flag", "POST"),
    ):
        visitor.expect(405, method, path)
        check(visitor.last_headers.get("allow") == allow, f"{method} {path}: allow {visitor.last_headers.get('allow')}")
    run.feed = WebSocketListener(ws_url(run.base_url, "/api/v1/community/ws"))
    check(run.feed.next() == {"type": "connected"}, "the public WebSocket must greet with a connected frame")
    ok("feed, report and WebSocket without a session; 401 for the private routes; 405 with allow")


def check_found_report(run, visitor):
    step("A visitor posts a found dog with photos full of metadata")
    originals = [("image/jpeg", tagged_jpeg()), ("image/png", tagged_png()), ("image/webp", tagged_webp())]
    for content_type, data in originals:
        check(SECRET in data and exif() in data, f"the {content_type} fixture must carry metadata")
    body = run.report_body(
        "found",
        custody_state="with_finder",
        location_note="By the kiosk",
        photos=[photo(content_type, data) for content_type, data in originals],
    )
    report, token = run.post_report(visitor, body)
    check(token is not None and token.startswith("crt_"), f"a visitor must get a management token: {token}")
    check(set(report) == DETAIL_KEYS, f"unexpected report fields: {sorted(set(report) ^ DETAIL_KEYS)}")
    check(len(report["photos"]) == 3 and report["can_manage"] is True, f"unexpected report: {report}")
    days = (datetime.strptime(report["expires_at"][:19], "%Y-%m-%dT%H:%M:%S") - datetime.utcnow()).total_seconds() / 86400
    check(29.9 < days < 30.1, f"a report must stay up for 30 days, not {days:.1f}")

    event = run.wait_event("community_report_created", lambda e: e["report"]["id"] == report["id"])
    check(set(event["report"]) == SUMMARY_KEYS, f"unexpected fields in the event: {event}")
    stranger = run.client("another visitor")
    feed = run.nearby(stranger)
    check(ids(feed["reports"]) == {report["id"]}, f"the report must be in the feed: {feed}")
    for where, payload in (("event", event), ("feed", feed)):
        text = json.dumps(payload)
        check(body["contact_info"] not in text and body["contact_name"] not in text, f"the {where} has contact details")

    detail = stranger.expect(200, "GET", f"{REPORTS}/{report['id']}")["report"]
    run.check_public(stranger.last_body, "the report")
    check(
        detail["contact_info"] == body["contact_info"] and detail["can_manage"] is False,
        f"a visitor must see how to reach the finder, and no more: {detail}",
    )

    for (content_type, original), stored in zip(originals, detail["photos"]):
        status, data = stranger.request("GET", stored["url"])
        headers = stranger.last_headers
        check(status == 200 and headers["content-type"] == content_type, f"{stored}: HTTP {status}, {headers}")
        check(headers.get("x-content-type-options") == "nosniff", f"{stored}: photos must be nosniff")
        for needle in (SECRET, b"Exif", b"EXIF", b"eXIf", b"ns.adobe.com", b"Photoshop", b"XMP", b"tEXt", b"zTXt", b"iTXt"):
            check(needle not in data, f"the served {content_type} still has {needle!r}")
        check(exif()[8:] not in data and len(data) < len(original), f"the served {content_type} still has its EXIF")
        if content_type == "image/jpeg":
            markers = jpeg_markers(data)
            check(not {0xE1, 0xED, 0xFE} & set(markers), f"metadata segments left: {[hex(m) for m in markers]}")
            check(JPEG[JPEG.index(b"\xff\xda") :] == data[data.index(b"\xff\xda") :], "the JPEG pixels changed")
        elif content_type == "image/png":
            check(png_chunks(data) == [b"IHDR", b"IDAT", b"IEND"], f"PNG chunks left: {png_chunks(data)}")
            check(PNG[PNG.index(b"IDAT") :] == data[data.index(b"IDAT") :], "the PNG pixels changed")
        else:
            check(WEBP[12:] in data, "the WebP pixels changed")

    # What a report must not be.
    visitor.expect_error(400, "POST", REPORTS, "contact_info", body=run.report_body("found", contact_info=None))
    fake = photo("image/jpeg", b"<svg xmlns='http://www.w3.org/2000/svg' onload='alert(1)'/>")
    visitor.expect_error(400, "POST", REPORTS, "photos.0", body=run.report_body("found", photos=[fake]))
    ok("3 photos served without EXIF, GPS, XMP, IPTC or text, pixels intact; contact only in the report")
    return report


def check_lost_report(run, visitor):
    step("A visitor posts a lost dog and closes it with the management token")
    body = run.report_body("lost", offset=0.01)
    report, token = run.post_report(visitor, body)
    path = f"{REPORTS}/{report['id']}"
    stranger = run.client("stranger")
    wrong = "crt_" + "A" * 43
    for headers in (None, {"X-Management-Token": wrong}, {"X-Management-Token": token[:-1]}):
        stranger.expect_error(403, "POST", f"{path}/resolve", "Only whoever posted", headers=headers)
    stranger.expect_error(403, "PATCH", path, "Only whoever posted", body={"colors": "Pink"})
    owner = run.sign_in("bystander")
    owner.expect_error(403, "POST", f"{path}/resolve", "Only whoever posted")

    managed = {"X-Management-Token": token}
    check(visitor.expect(200, "GET", path, headers=managed)["report"]["can_manage"] is True, "the token must manage")
    edited = visitor.expect(200, "PATCH", path, body={"location_note": "Near the park"}, headers=managed)["report"]
    check(edited["location_note"] == "Near the park" and edited["colors"] == body["colors"], f"{edited}")
    run.wait_event("community_report_updated", lambda e: e["report"]["id"] == report["id"])

    resolved = visitor.expect(200, "POST", f"{path}/resolve", body={"management_token": token})["report"]
    check(resolved["status"] == "reunited" and resolved["contact_info"] == body["contact_info"], f"{resolved}")
    event = run.wait_event("community_report_resolved", lambda e: e["report_id"] == report["id"])
    check(event == {"type": "community_report_resolved", "report_id": report["id"], "status": "reunited"}, f"{event}")
    check(report["id"] not in ids(run.nearby(stranger)["reports"]), "a reunited dog must leave the feed")
    check(report["id"] in ids(run.nearby(stranger, status="reunited")["reports"]), "the reunited list must have it")
    after = stranger.expect(200, "GET", path)["report"]
    check(after["contact_info"] is None and after["contact_name"] is None, f"contact details must be hidden: {after}")
    check(visitor.expect(200, "POST", f"{path}/resolve", headers=managed)["report"]["status"] == "reunited", "again")
    stranger.expect_error(409, "POST", f"{path}/updates", "no longer active",
                          body={"kind": "comment", "body": "Late", "author_name": "Leo"})  # fmt: skip
    ok("403 without the token, reunited with it; off the feed, contact details hidden")


def create_pet(run, owner, name, **settings):
    created = owner.expect(
        201, "POST", "/api/v1/devices", body={"name": f"{name} {run.id}", "hardware_id": f"vcr-{run.id}-{name}", **settings}
    )
    run.devices.append((owner, created["id"]))
    run.private += [created["device_token"], created["hardware_id"]]
    return created


def upload(run, pet, latitude, longitude):
    run.client("collar", pet["device_token"]).expect(
        201,
        "POST",
        "/api/v1/telemetry",
        body={"device_id": pet["id"], "latitude": latitude, "longitude": longitude, "recorded_at": iso(time.time() - 5)},
    )


def check_collar(run, visitor):
    step("A pet with a collar: public only while its owner reports it lost")
    owner, other = run.sign_in("collar-owner"), run.sign_in("other-owner")
    at = (run.latitude - 0.02, run.longitude)
    luna = create_pet(run, owner, "Kira", map_visibility="community", approximate_location=True)
    hidden = create_pet(run, owner, "Milo", map_visibility="private")
    upload(run, luna, *at)
    upload(run, hidden, run.latitude - 0.03, run.longitude)
    check(run.nearby(visitor)["lost_pets"] == [], "a pet that is not lost must not be public, community-shared or not")

    owner.expect(200, "POST", f"/api/v1/devices/{luna['id']}/lost")
    owner.expect(200, "POST", f"/api/v1/devices/{hidden['id']}/lost")
    pets = run.nearby(visitor)["lost_pets"]
    check(ids(pets, "pet_id") == {luna["id"]}, f"only the lost, non-private pet may be public: {pets}")
    check(
        abs(pets[0]["latitude"] - at[0]) < 1e-6 and abs(pets[0]["longitude"] - at[1]) < 1e-6
        and pets[0]["is_approximate"] is False,
        f"a lost pet must be at its exact position: {pets[0]}",
    )  # fmt: skip
    check(run.nearby(visitor, kind="found")["lost_pets"] == [], "kind=found must not list lost pets")

    linked = run.report_body("lost", offset=-0.02, linked_device_id=luna["id"], contact_info=None, contact_name=None)
    visitor.expect_error(400, "POST", REPORTS, "requires signing in", body={**linked, "contact_info": "x@example.com"})
    other.expect_error(404, "POST", REPORTS, "Device not found", body=linked)
    report, token = run.post_report(owner, linked)
    check(token is None and report["linked_pet_id"] == luna["id"], f"an owner manages without a token: {report}")
    owner.expect_error(409, "POST", REPORTS, "already has an active report", body=linked)
    check(owner.expect(200, "GET", f"{REPORTS}/{report['id']}")["report"]["can_manage"] is True, "owner session")
    check(other.expect(200, "GET", f"{REPORTS}/{report['id']}")["report"]["can_manage"] is False, "another owner")

    private_report, _ = run.post_report(
        owner, run.report_body("lost", offset=-0.03, linked_device_id=hidden["id"], pet_name="Milo")
    )
    seen = visitor.expect(200, "GET", f"{REPORTS}/{private_report['id']}")["report"]
    check(seen["linked_pet_id"] is None, f"a Private pet must not be named by its report: {seen}")
    check(hidden["id"] not in visitor.last_body.decode("utf-8"), "a Private pet's id must not be in its report")

    owner.expect(200, "DELETE", f"/api/v1/devices/{luna['id']}/lost")
    run.wait_event("community_report_resolved", lambda e: e["report_id"] == report["id"])
    feed = run.nearby(visitor)
    check(feed["lost_pets"] == [] and report["id"] not in ids(feed["reports"]), f"a found pet must leave the feed: {feed}")
    ok("exact position while lost, nothing about its owner; Private stays private; found closes the linked report")


def check_community(run, visitor, found):
    step("Comments, sightings and links between a found and a lost report")
    lost, _ = run.post_report(visitor, run.report_body("lost", offset=0.02, pet_name=XSS, description=XSS))
    lost_updates, found_updates = f"{REPORTS}/{lost['id']}/updates", f"{REPORTS}/{found['id']}/updates"
    neighbor = run.client("neighbor")

    comment = neighbor.expect(
        201, "POST", lost_updates, body={"kind": "comment", "body": XSS, "author_name": "Leo"}
    )["update"]
    check(comment["body"] == XSS and comment["author_name"] == "Leo", f"text must come back unchanged: {comment}")
    event = run.wait_event("community_report_update_added", lambda e: e["update"]["id"] == comment["id"])
    check(event["report_id"] == lost["id"] and event["update"] == comment, f"{event}")

    neighbor.expect_error(400, "POST", lost_updates, "author_name", body={"kind": "comment", "body": "Hi"})
    sighting = {"kind": "sighting", "body": "Running north", "author_name": "Leo"}
    neighbor.expect_error(400, "POST", lost_updates, "latitude and longitude", body=sighting)
    pin = {"latitude": run.latitude + 0.021, "longitude": run.longitude + 0.001}
    seen = neighbor.expect(201, "POST", lost_updates, body={**sighting, **pin})["update"]
    check(abs(seen["latitude"] - pin["latitude"]) < 1e-6 and seen["observed_at"] is not None, f"{seen}")

    link = {"kind": "match_link", "body": "Same white paws", "author_name": "Leo", "linked_report_id": lost["id"]}
    neighbor.expect_error(400, "POST", lost_updates, "linked to itself", body=link)
    linked = neighbor.expect(201, "POST", found_updates, body=link)["update"]
    check(linked["linked_report"]["id"] == lost["id"], f"{linked}")
    for report, end in ((found, lost), (lost, found)):
        updates = visitor.expect(200, "GET", f"{REPORTS}/{report['id']}")["report"]["updates"]
        ends = [u["linked_report"]["id"] for u in updates if u["kind"] == "match_link"]
        check(ends == [end["id"]], f"the link must show on both reports: {updates}")

    # A signed-in owner who gives no name is not unmasked.
    member = run.sign_in("member")
    note = member.expect(201, "POST", lost_updates, body={"kind": "comment", "body": "Sharing this"})["update"]
    check(note["author_name"] == "Member", f"an account name must not be published: {note}")

    evil = {"Origin": "https://evil.example"}
    body = {"kind": "comment", "body": "Forged", "author_name": "Leo"}
    neighbor.expect_error(403, "POST", lost_updates, "Cross-origin", body=body, headers=evil)
    cookie = {"Cookie": f"{SESSION_COOKIE}={member.token}"}
    browser = run.client("member's browser")
    browser.expect_error(403, "POST", lost_updates, "Cross-origin", body=body, headers={**evil, **cookie})
    browser.expect_error(403, "POST", REPORTS, "Cross-origin", body=run.report_body("lost"), headers={**evil, **cookie})
    same = {"Origin": run.base_url.rstrip("/"), **cookie}
    browser.expect(201, "POST", lost_updates, body={"kind": "comment", "body": "From the app"}, headers=same)
    updates = visitor.expect(200, "GET", f"{REPORTS}/{lost['id']}")["report"]["updates"]
    check(len(updates) == 5 and all(update["body"] != "Forged" for update in updates), f"{updates}")
    ok("comment, sighting and two-way link, live; markup is plain text; other origins are 403")
    return lost


def check_moderation(run, visitor, report, bystander):
    step("Flags, admin removal and its audit entry")
    path = f"{REPORTS}/{report['id']}"
    photo_url = report["photos"][0]["url"]
    for _ in range(3):
        check(visitor.expect(200, "POST", f"{path}/flag") == {"flagged": True}, "flagging must succeed")
    bystander.expect(200, "POST", f"{path}/flag")

    admin = run.sign_in("admin", email=run.args.admin_email)
    check(admin.owner["role"] == "admin", f"{run.args.admin_email} is not an admin: is it listed in ADMIN_EMAILS?")
    remove = f"{ADMIN_REPORTS}/{report['id']}/remove"
    for method, target in (("GET", ADMIN_REPORTS), ("POST", remove)):
        visitor.expect(401, method, target)
        bystander.expect(403, method, target)
    listed = admin.expect(200, "GET", ADMIN_REPORTS, query={"flagged_only": "true", "status": "active", "limit": 200})
    row = next((r for r in listed["reports"] if r["id"] == report["id"]), None)
    check(row is not None and row["flag_count"] == 2, f"two clients flagged the report, so it must count 2: {row}")
    check(row["owner_id"] is None and row["contact_info"], f"{row}")

    removed = admin.expect(200, "POST", remove)
    check(removed["changed"] is True and removed["report"]["status"] == "removed", f"{removed}")
    run.wait_event("community_report_resolved", lambda e: e["report_id"] == report["id"] and e["status"] == "removed")
    check(admin.expect(200, "POST", remove)["changed"] is False, "removing it again must change nothing")
    for client in (visitor, admin):
        client.expect(404, "GET", path)
        client.expect(404, "GET", photo_url)
    for status in ("active", "reunited"):
        check(report["id"] not in ids(run.nearby(visitor, status=status)["reports"]), "a removed report must be gone")
    logs = admin.expect(
        200, "GET", "/api/v1/admin/audit-logs", query={"action": "community_report_removed", "limit": 200}
    )["audit_logs"]
    entries = [entry for entry in logs if entry["target_id"] == report["id"]]
    check(
        len(entries) == 1
        and entries[0]["target_type"] == "community_report"
        and entries[0]["actor_email"] == run.args.admin_email
        and entries[0]["metadata"]["kind"] == "found"
        and entries[0]["metadata"]["flag_count"] == 2,
        f"expected exactly one audit entry: {entries}",
    )
    ok("each client's flags count once; removed is 404 for everyone, photo too; one audit entry")


def check_rate_limit(run):
    step("Too many reports from one address")
    limit = run.args.report_limit
    spammer = run.client("spammer")
    accepted = 0
    # The limit is checked before the body, so empty ones do and nothing is posted.
    while spammer.request("POST", REPORTS, body={})[0] == 400:
        accepted += 1
        check(accepted <= limit, f"{accepted} requests passed a limit of {limit} per hour (see --report-limit)")
    spammer.expect_error(429, "POST", REPORTS, "Too many requests", body=run.report_body("lost"))
    retry_after = int(spammer.last_headers.get("retry-after", "0"))
    check(0 < retry_after <= 3600, f"429 must say when to retry: {spammer.last_headers}")
    run.nearby(spammer)
    status, _ = run.client("somebody else").request("POST", REPORTS, body={})
    if status == 400:
        check(accepted == limit, f"a new address must have {limit} requests per hour, not {accepted}")
        ok(f"429 after {limit} requests, retry-after {retry_after} s; other addresses and reading still work")
    else:
        check(status == 429, f"unexpected HTTP {status}")
        ok(f"429 with retry-after {retry_after} s; X-Forwarded-For is ignored (TRUSTED_PROXY_COUNT=0)")


def clean_up(run):
    """Close what is still open, so a demo database keeps no test reports or pets."""
    for client, report_id, token in run.open_reports:
        headers = {"X-Management-Token": token} if token else None
        client.request("POST", f"{REPORTS}/{report_id}/resolve", headers=headers)
    for owner, device_id in run.devices:
        owner.request("DELETE", f"/api/v1/devices/{device_id}")
    if run.feed is not None:
        run.feed.close()


def run_checks(run):
    visitor = run.client("visitor")
    check(visitor.expect(200, "GET", "/health").get("status") == "ok", "the API is not healthy")
    log(f"Run {run.id} against {run.base_url}, around {run.latitude}, {run.longitude}")
    check_public_reading(run, visitor)
    found = check_found_report(run, visitor)
    check_lost_report(run, visitor)
    check_collar(run, visitor)
    check_community(run, visitor, found)
    check_moderation(run, visitor, found, run.sign_in("flagger"))
    check_rate_limit(run)
    log("")
    log("PASS: all community report checks succeeded")


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--base-url", default="http://localhost:8080", help="API base URL (default: %(default)s)")
    parser.add_argument(
        "--admin-email",
        default="ci-admin@example.com",
        help="an email listed in the stack's ADMIN_EMAILS (default: %(default)s)",
    )
    parser.add_argument(
        "--report-limit",
        type=int,
        default=DEFAULT_REPORT_LIMIT,
        help="the stack's COMMUNITY_REPORTS_PER_HOUR (default: %(default)s)",
    )
    run = Run(parser.parse_args())
    try:
        run_checks(run)
    except CheckFailed as error:
        print(f"FAILED: {error}", file=sys.stderr, flush=True)
        return 1
    finally:
        try:
            clean_up(run)
        except CheckFailed as error:
            print(f"Could not clean up: {error}", file=sys.stderr, flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
