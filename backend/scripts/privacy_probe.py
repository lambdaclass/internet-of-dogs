#!/usr/bin/env python3
"""Adversarial privacy probe for the community map (P0 of
research/location-privacy.md, verification matrix in section 5.2).

Creates three owners against a running API through the development sign-in
(POST /api/v1/auth/dev-session, so the API must run with
DEV_AUTH_ENABLED=true): a victim V, a Sybil S and an attacker A. A owns no pets; it only reads GET /api/v1/community/pets and
listens on its account-wide /api/v1/ws, exactly like a scraper would. Every
probe runs at a random remote location (printed with its --seed), so other
pets in the database never fall inside a probe area.

T1a  SQL LIMIT oracle, noninterference. V shares a pet with the community at
     an approximate position and uploads fix P1 inside a 150 m cell C. S
     places a dummy pet D (exact, with an older timestamp) outside C, inside
     every attack area, and a second dummy D2 (newer than P1) outside the
     attack areas. A records the raw bytes of a fixed suite of queries
     (anywhere, bounding boxes, circles; limit 1, 2, default and 500;
     lost_only true and false). V then uploads P2, about 80 m from P1 in the
     same cell and newer than D2. The same suite must return byte-identical
     bodies (recorded_at included; ordering by the real fix's timestamp
     would put V ahead of D2), and A must receive no WebSocket frame. A
     positive control (a fix in the next cell) must change the answers.

T1b  The active attack of section 2.3. A binary-searches max_lat and then
     max_lng of a bounding box with limit=1 ("is D displaced?"), and the
     radius of circles around three centres (trilaterating the result). The
     boundary must converge to V's published anchor
     (community_lat/community_lng), never to the real fix. The complete
     oracle transcript (every answer, byte for byte) must be identical
     while V is at P1 and at P2: zero bits distinguish the two fixes. The
     attacker's estimate must not be closer to the real fix than the anchor.

T5   Live decoupling. Switching tracking_mode to "live" (without POST
     /lost) sends A no frame and changes nothing A sees: a community pet
     stays approximate and not lost, and a lost_only pet stays invisible,
     even after uploading while live. Positive control: POST .../lost shows
     the lost_only pet (one exact frame) and DELETE .../lost removes it (one
     removal frame).

T6   Default visibility. A device created without map_visibility is
     lost_only with approximate_location=true, and after uploading fixes it
     is invisible to A (REST and WebSocket).

T7   No duplicate frames. Five consecutive fixes spread inside one 150 m
     cell (plus a batch of three more) produce exactly one
     community_pet_updated frame for A, and the published recorded_at stays
     that of the first fix. Positive control: a fix in the next cell
     produces exactly one more frame.

T8   The serving cell stays private. V uploads a single fix and two batches
     with a marker "cell" (synthetic, random) and two neighbors. No upload
     response (201 or 409), community response (pets and Lost & Found
     reports, before and while V's pet is lost), WebSocket frame (A's, and
     V's own) or other device endpoint may contain a cell key or a marker
     value. Positive control: V reads the markers back from
     GET /api/v1/devices/:id/cells, one observation per stored upload; A gets
     404 and an anonymous caller 401.

Throughout, every community pet A receives must carry only the public
fields, and no community response may contain V's or S's email or display
name, nor any key of a cell. A, which owns no devices, must never receive a
private event.

Run it against a quiescent stack (as CI does): the "anywhere" probes cover
the whole map, so another client uploading meanwhile can change them.

With --verify every probe runs and the script exits 1 if any failed,
printing what differed. Without --verify it prints the same report and
always exits 0 (useful to watch the attack against another build).

Uses only the Python 3 standard library (plus the WebSocket client and grid
helpers of the sibling simulate_collar.py).

    DEV_AUTH_ENABLED=true docker compose up --build -d   # in backend/
    python3 scripts/privacy_probe.py --verify
    python3 scripts/privacy_probe.py --base-url http://localhost:18081 --seed 42 --verify
"""

import argparse
import json
import math
import os
import random
import re
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid
from datetime import datetime, timedelta, timezone

# The WebSocket client, the community grid and the failure type are shared
# with the collar simulator (a sibling file without import side effects).
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from simulate_collar import (  # noqa: E402
    CheckFailed,
    check,
    community_cell,
    community_cell_bounds,
    haversine_m,
    iso,
    open_listener,
)

CELL_SIZE_M = 150.0
APPROXIMATE_RADIUS_M = 150
COMMUNITY_PET_KEYS = {
    "pet_id",
    "name",
    "owner_handle",
    "status",
    "is_lost",
    "latitude",
    "longitude",
    "is_approximate",
    "approximate_radius_m",
    "recorded_at",
}
# Every key of the "cell" of a telemetry request (protocol/README.md, section
# 3.3), and of the endpoint that reads it back.
CELL_KEYS = {
    "cell",
    "cells",
    "rat",
    "mcc",
    "mnc",
    "tac",
    "cell_id",
    "pci",
    "earfcn",
    "rsrp",
    "rsrq",
    "rssi",
    "sinr",
    "neighbors",
    "observations",
}
COMMUNITY_EVENTS = ("community_pet_updated", "community_pet_removed")
# Wait this long after the last request before bounding the WebSocket stream
# with a ping, so every frame already published has been delivered.
WS_SETTLE_SECONDS = 0.5
# Bisection resolution: about 1 mm in latitude, 5 mm in radius.
BOX_RESOLUTION_DEG = 1e-8
CIRCLE_RESOLUTION_M = 0.005
# Published anchors are rounded to 6 decimals; the box boundary is inclusive.
BOX_TOLERANCE_DEG = 2e-8
# PostGIS's sphere and haversine_m's differ by a few micrometres per km.
CIRCLE_TOLERANCE_M = 0.05
TRILATERATION_TOLERANCE_M = 0.5
# Sites are this far apart in latitude (about 5.5 km), one per probe.
SITE_SPACING_DEG = 0.05


def utc_now():
    return datetime.now(timezone.utc).replace(microsecond=0)


def fmt(value, decimals=9):
    """A query parameter number: fixed-point (the API parses neither
    exponents nor a missing decimal point reliably)."""
    return f"{value:.{decimals}f}"


def pets_of(raw):
    return json.loads(raw)["pets"]


def canonical(pet):
    return json.dumps(pet, sort_keys=True)


def log(message):
    print(message, flush=True)


# HTTP ---------------------------------------------------------------------------


class Client:
    """A JSON client that also keeps the raw response bytes. With a session
    token, every request carries `Authorization: Bearer pts_...`."""

    def __init__(self, base_url, session_token=None):
        self.base_url = base_url.rstrip("/")
        self.session_token = session_token

    def raw(self, method, path, body=None, query=None, headers=None):
        url = self.base_url + path
        if query:
            url += "?" + urllib.parse.urlencode(query)
        all_headers = {"Accept": "application/json"}
        if self.session_token:
            all_headers["Authorization"] = f"Bearer {self.session_token}"
        data = None
        if body is not None:
            data = json.dumps(body).encode("utf-8")
            all_headers["Content-Type"] = "application/json"
        all_headers.update(headers or {})
        request = urllib.request.Request(url, data=data, method=method, headers=all_headers)
        try:
            with urllib.request.urlopen(request, timeout=10) as response:
                return response.status, response.read()
        except urllib.error.HTTPError as error:
            return error.code, error.read()
        except urllib.error.URLError as error:
            raise CheckFailed(f"{method} {url} failed: {error.reason}") from error

    def call(self, status, method, path, body=None, query=None, headers=None):
        actual, raw = self.raw(method, path, body=body, query=query, headers=headers)
        check(
            actual == status,
            f"{method} {path}: expected HTTP {status}, got {actual}: {raw[:500]!r}",
        )
        return json.loads(raw) if raw else None


# Geometry ------------------------------------------------------------------------


class Site:
    """One 150 m community grid cell and a local metric frame anchored at its
    south-west corner: point(north, east) is that many grid metres north and
    east of the corner (the cell spans 0..150 on both axes)."""

    def __init__(self, latitude, longitude):
        self.row, self.column = community_cell(latitude, longitude)
        min_lat, max_lat, min_lng, max_lng = community_cell_bounds(self.row, self.column)
        self.lat0, self.lng0 = min_lat, min_lng
        self.lat_per_m = (max_lat - min_lat) / CELL_SIZE_M
        self.lng_per_m = (max_lng - min_lng) / CELL_SIZE_M

    @property
    def cell(self):
        return (self.row, self.column)

    def point(self, north, east):
        return (
            round(self.lat0 + north * self.lat_per_m, 7),
            round(self.lng0 + east * self.lng_per_m, 7),
        )

    def box(self, south, west, north, east):
        """(min_lat, max_lat, min_lng, max_lng) of a box in local metres."""
        min_lat, min_lng = self.point(south, west)
        max_lat, max_lng = self.point(north, east)
        return (min_lat, max_lat, min_lng, max_lng)

    def around(self, point, half_m):
        lat, lng = point
        return (
            lat - half_m * self.lat_per_m,
            lat + half_m * self.lat_per_m,
            lng - half_m * self.lng_per_m,
            lng + half_m * self.lng_per_m,
        )


def box_query(box, limit=None, lost_only=None):
    min_lat, max_lat, min_lng, max_lng = box
    query = [
        ("min_lat", fmt(min_lat)),
        ("max_lat", fmt(max_lat)),
        ("min_lng", fmt(min_lng)),
        ("max_lng", fmt(max_lng)),
    ]
    return with_options(query, limit, lost_only)


def circle_query(center, radius_m, limit=None, lost_only=None):
    query = [("lat", fmt(center[0])), ("lng", fmt(center[1])), ("radius_m", fmt(radius_m, 4))]
    return with_options(query, limit, lost_only)


def with_options(query, limit, lost_only):
    if limit is not None:
        query.append(("limit", str(limit)))
    if lost_only is not None:
        query.append(("lost_only", lost_only))
    return tuple(query)


def trilaterate(centres, distances, start):
    """The (lat, lng) whose great-circle distances to `centres` best match
    `distances` (Gauss-Newton on haversine_m, numeric Jacobian)."""
    lat, lng = start
    step = 1e-6
    for _ in range(30):
        rows, residuals = [], []
        for centre, distance in zip(centres, distances):
            here = haversine_m(centre, (lat, lng))
            d_lat = (haversine_m(centre, (lat + step, lng)) - here) / step
            d_lng = (haversine_m(centre, (lat, lng + step)) - here) / step
            rows.append((d_lat, d_lng))
            residuals.append(here - distance)
        # Normal equations (J^T J) delta = -J^T r for two unknowns.
        a = sum(r[0] * r[0] for r in rows)
        b = sum(r[0] * r[1] for r in rows)
        c = sum(r[1] * r[1] for r in rows)
        g0 = sum(r[0] * e for r, e in zip(rows, residuals))
        g1 = sum(r[1] * e for r, e in zip(rows, residuals))
        determinant = a * c - b * b
        if determinant == 0:
            break
        delta_lat = -(c * g0 - b * g1) / determinant
        delta_lng = -(a * g1 - b * g0) / determinant
        lat, lng = lat + delta_lat, lng + delta_lng
        if abs(delta_lat) < 1e-12 and abs(delta_lng) < 1e-12:
            break
    return lat, lng


# The probe -----------------------------------------------------------------------


class Device:
    def __init__(self, payload, token, owner_label):
        self.payload = payload
        self.id = payload["id"]
        self.name = payload["name"]
        self.token = token
        self.owner_label = owner_label


class Probe:
    def __init__(self, args):
        self.args = args
        self.base_url = args.base_url.rstrip("/")
        self.anon = Client(self.base_url)
        self.seed = args.seed if args.seed is not None else random.SystemRandom().randrange(2**32)
        rng = random.Random(self.seed)
        while True:
            latitude, longitude = rng.uniform(-55.0, 50.0), rng.uniform(-170.0, 170.0)
            # Keep clear of the demo pets of the simulators (Buenos Aires).
            if abs(latitude + 34.6) > 1.0 or abs(longitude + 58.4) > 1.0:
                break
        self.origin = (latitude, longitude)
        # Every upload gets the next recorded_at slot, oldest first, all in
        # the past (the API rejects fixes more than 5 minutes ahead).
        self.clock = utc_now() - timedelta(minutes=45)
        self.listener = None
        self.secrets = []  # strings that must never appear in community data
        self.cell_markers = set()  # numbers only the cells endpoint may return
        self.victim = self.sybil = self.attacker = None

    # Setup ------------------------------------------------------------------

    def site(self, index):
        return Site(self.origin[0] + index * SITE_SPACING_DEG, self.origin[1])

    def sign_in(self, label):
        """A fresh owner (a unique email) through the development sign-in."""
        email = f"probe-{label.lower()}-{uuid.uuid4().hex[:12]}@example.com"
        display_name = f"Probe {label} {uuid.uuid4().hex[:6]}"
        path = "/api/v1/auth/dev-session"
        status, raw = self.anon.raw("POST", path, body={"email": email, "display_name": display_name})
        check(
            status != 404,
            f"POST {path} returned 404: development sign-in is off. Start the API with "
            "DEV_AUTH_ENABLED=true (development only; production refuses it).",
        )
        check(status == 200, f"POST {path}: expected HTTP 200, got {status}: {raw[:500]!r}")
        payload = json.loads(raw)
        owner = payload["owner"]
        check(
            owner["email"] == email and owner["display_name"] == display_name and owner["role"] == "owner",
            f"unexpected new owner: {owner}",
        )
        check(owner["community_handle"] is None, f"a new owner must have no community handle: {owner}")
        self.secrets += [email, display_name]
        return Client(self.base_url, payload["session_token"])

    def setup(self):
        log(f"==> Probe sites around ({self.origin[0]:.5f}, {self.origin[1]:.5f}), --seed {self.seed}")
        health = self.anon.call(200, "GET", "/health")
        check(health.get("status") == "ok", f"unexpected health payload: {health}")
        self.victim = self.sign_in("Victim")
        self.sybil = self.sign_in("Sybil")
        self.attacker = self.sign_in("Attacker")
        self.listener = open_listener(self.base_url, "/api/v1/ws", self.attacker.session_token)
        log("    ok  signed in victim V, Sybil S and attacker A (dev-session); A listens on /api/v1/ws")

    def create_device(self, owner, owner_label, name, **sharing):
        body = {"name": name, "hardware_id": f"probe-{uuid.uuid4().hex[:12]}", **sharing}
        created = owner.call(201, "POST", "/api/v1/devices", body=body)
        token = created.pop("device_token")
        expected = {"map_visibility": "lost_only", "approximate_location": True, **sharing}
        check(
            {key: created[key] for key in expected} == expected,
            f"POST /api/v1/devices {body}: expected {expected}, got {created}",
        )
        check(
            created["is_lost"] is False and created["lost_since"] is None and created["lost_expires_at"] is None,
            f"a new device must not be lost: {created}",
        )
        return Device(created, token, owner_label)

    def next_time(self):
        self.clock += timedelta(seconds=10)
        check(self.clock < utc_now(), "the probe ran out of past timestamps")
        return iso(self.clock)

    def fix(self, device, point):
        return {
            "device_id": device.id,
            "recorded_at": self.next_time(),
            "latitude": point[0],
            "longitude": point[1],
            "accuracy_m": 5.0,
            "battery_pct": 80,
        }

    def upload(self, device, point):
        body = self.fix(device, point)
        stored = self.anon.call(
            201, "POST", "/api/v1/telemetry", body=body, headers={"Authorization": f"Bearer {device.token}"}
        )["telemetry"]
        check(
            (stored["recorded_at"], stored["latitude"], stored["longitude"])
            == (body["recorded_at"], body["latitude"], body["longitude"]),
            f"{device.name}: stored {stored}, sent {body}",
        )
        return body

    def upload_batch(self, device, points):
        bodies = [self.fix(device, point) for point in points]
        result = self.anon.call(
            201,
            "POST",
            "/api/v1/telemetry/batch",
            body={"device_id": device.id, "points": [{k: v for k, v in b.items() if k != "device_id"} for b in bodies]},
            headers={"Authorization": f"Bearer {device.token}"},
        )
        check(result["accepted"] == len(points), f"{device.name}: batch not fully accepted: {result}")
        return bodies

    def real_fix(self, owner, device):
        """The owner's own view of the newest fix (devices.last_*)."""
        latest = owner.call(200, "GET", f"/api/v1/devices/{device.id}/latest")["telemetry"]
        return (latest["latitude"], latest["longitude"]), latest["recorded_at"]

    # Attacker views ------------------------------------------------------

    def community_raw(self, query):
        status, raw = self.attacker.raw("GET", "/api/v1/community/pets", query=list(query))
        check(status == 200, f"GET /api/v1/community/pets?{urllib.parse.urlencode(query)}: HTTP {status} {raw[:300]!r}")
        text = raw.decode("utf-8")
        for secret in self.secrets:
            check(secret not in text, f"a community response contains an owner's private detail {secret!r}")
        for pet in pets_of(raw):
            check_public(pet, "GET /api/v1/community/pets")
        self.check_no_cell(json.loads(raw), "GET /api/v1/community/pets")
        return raw

    def check_no_cell(self, value, where):
        """No key of a cell and no marker value, at any depth. Markers are
        compared as JSON numbers, and as whole numbers inside strings."""
        if isinstance(value, dict):
            leaked = CELL_KEYS & set(value)
            check(not leaked, f"{where}: contains the cell keys {sorted(leaked)}: {value}")
            for item in value.values():
                self.check_no_cell(item, where)
        elif isinstance(value, list):
            for item in value:
                self.check_no_cell(item, where)
        elif isinstance(value, str):
            numbers = {int(number) for number in re.findall(r"(?<![0-9a-fA-F.-])[0-9]+(?![0-9a-fA-F.-])", value)}
            check(not numbers & self.cell_markers, f"{where}: contains a marker cell value in {value!r}")
        elif isinstance(value, (int, float)) and not isinstance(value, bool):
            check(value not in self.cell_markers, f"{where}: contains the marker cell value {value}")

    def find_pet(self, device, site):
        """A's view of `device` (None while hidden): the whole map, a box
        around the site and lost_only=true must agree."""
        views = []
        for query in (
            with_options([], 500, None),
            box_query(site.box(-600, -600, 750, 750), 500),
        ):
            matches = [pet for pet in pets_of(self.community_raw(query)) if pet["pet_id"] == device.id]
            check(len(matches) <= 1, f"{device.name} listed twice: {matches}")
            views.append(matches[0] if matches else None)
        check(views[0] == views[1], f"{device.name}: the whole map and a box disagree: {views}")
        lost = [p for p in pets_of(self.community_raw(with_options([], 500, "true"))) if p["pet_id"] == device.id]
        pet = views[0]
        check(
            lost == ([pet] if pet is not None and pet["is_lost"] else []),
            f"{device.name}: lost_only=true shows {lost}, the map shows {pet}",
        )
        return pet

    def drain(self):
        """Every frame A received since the previous drain. A owns no
        devices, so only community frames may arrive."""
        time.sleep(WS_SETTLE_SECONDS)
        self.listener.send_text("ping")
        messages = self.listener.collect_until(lambda message: message.get("type") == "pong")[:-1]
        for message in messages:
            kind = message.get("type")
            check(kind in COMMUNITY_EVENTS, f"A (who owns no devices) received a private event: {message}")
            if kind == "community_pet_updated":
                check_public(message["pet"], "community_pet_updated frame")
            text = json.dumps(message)
            self.check_no_cell(message, f"{kind} frame")
            for secret in self.secrets:
                check(secret not in text, f"a community frame contains an owner's private detail {secret!r}")
        return messages


def check_public(pet, where):
    check(set(pet) == COMMUNITY_PET_KEYS, f"{where}: a community pet must carry exactly the public fields: {pet}")


def frames_for(messages, device):
    out = []
    for message in messages:
        if message["type"] == "community_pet_updated" and message["pet"]["pet_id"] == device.id:
            out.append(message)
        elif message["type"] == "community_pet_removed" and message["pet_id"] == device.id:
            out.append(message)
    return out


def summary(messages):
    return [
        (m["type"].replace("community_pet_", ""), m["pet"]["recorded_at"] if "pet" in m else None) for m in messages
    ]


def check_approximate(pet, site, fix, where):
    check(
        pet["is_approximate"] is True
        and pet["approximate_radius_m"] == APPROXIMATE_RADIUS_M
        and pet["is_lost"] is False
        and pet["status"] == "community",
        f"{where}: expected an approximate, non-lost pet: {pet}",
    )
    anchor = (pet["latitude"], pet["longitude"])
    check(
        community_cell(*anchor) == site.cell,
        f"{where}: the anchor {anchor} is not in the fix's cell {site.cell} (it is in {community_cell(*anchor)})",
    )
    distance = haversine_m(anchor, (fix["latitude"], fix["longitude"]))
    check(distance <= APPROXIMATE_RADIUS_M, f"{where}: the anchor is {distance:.1f} m from the fix")
    return anchor


def check_exact(pet, fix, lost, where):
    check(
        pet["is_approximate"] is False
        and pet["approximate_radius_m"] is None
        and pet["is_lost"] is lost
        and pet["status"] == ("lost" if lost else "community")
        and (pet["latitude"], pet["longitude"]) == (fix["latitude"], fix["longitude"])
        and pet["recorded_at"] == fix["recorded_at"],
        f"{where}: expected the exact fix {fix} (is_lost={lost}), got {pet}",
    )


# T1: the LIMIT oracle -------------------------------------------------------------


class Oracle:
    """The membership oracle of section 2.3: with limit=1, is the Sybil's
    dummy D displaced by a newer pet in the area? Every answer is recorded
    with the raw response, so two runs can be compared byte for byte."""

    def __init__(self, probe, victim, dummy, phase):
        self.probe, self.victim, self.dummy, self.phase = probe, victim, dummy, phase
        self.transcript = []

    def displaced(self, query):
        raw = self.probe.community_raw(query)
        ids = [pet["pet_id"] for pet in pets_of(raw)]
        check(
            set(ids) <= {self.victim.id, self.dummy.id},
            f"{self.phase}: another pet fell inside a probe area ({ids}); rerun with another --seed",
        )
        answer = self.dummy.id not in ids
        self.transcript.append((query, answer, raw))
        return answer

    def bisect(self, low, high, query_at, resolution, decimals):
        """The smallest value in (low, high] where D is displaced, given
        that it is not at `low` and is at `high`."""
        check(
            not self.displaced(query_at(low)),
            f"{self.phase}: bracket: D is already displaced at {low} (?{urllib.parse.urlencode(query_at(low))})",
        )
        check(
            self.displaced(query_at(high)),
            f"{self.phase}: bracket: D is not displaced at {high} (?{urllib.parse.urlencode(query_at(high))})",
        )
        while high - low > resolution:
            middle = round((low + high) / 2, decimals)
            if middle in (low, high):
                break
            if self.displaced(query_at(middle)):
                high = middle
            else:
                low = middle
        return high


def oracle_attack(probe, site, victim, dummy, dummy_point, phase):
    """Run the bounding-box and circle binary searches of section 2.3 and
    return (transcript, box estimate, circle distances, trilaterated estimate)."""
    oracle = Oracle(probe, victim, dummy, phase)
    # D sits 500 m south-west of the cell, so it is inside every probe area;
    # the brackets reach 500 m past the cell on every side, so even a server
    # that filtered on the real fix with a 0.002 degree margin would be
    # bracketed (and caught converging somewhere else).
    south, west = site.point(-530, -530)
    north, east = site.point(650, 650)
    low_lat, low_lng = site.point(-480, -480)

    def lat_box(max_lat):
        return box_query((south, max_lat, west, east), limit=1)

    def lng_box(max_lng):
        return box_query((south, north, west, max_lng), limit=1)

    box_lat = oracle.bisect(low_lat, north, lat_box, BOX_RESOLUTION_DEG, 9)
    box_lng = oracle.bisect(low_lng, east, lng_box, BOX_RESOLUTION_DEG, 9)

    centres = [dummy_point, site.point(-500, -400), site.point(-400, -500)]
    distances = []
    for centre in centres:
        distances.append(
            oracle.bisect(
                110.0,
                1500.0,
                lambda radius, centre=centre: circle_query(centre, radius, limit=1),
                CIRCLE_RESOLUTION_M,
                4,
            )
        )
    estimate = trilaterate(centres, distances, site.point(75, 75))
    return oracle.transcript, (box_lat, box_lng), centres, distances, estimate


def check_attack(result, anchor, real, phase):
    """The attack recovers the published anchor and nothing closer to the
    real fix. Returns a one-line report."""
    transcript, (box_lat, box_lng), centres, distances, estimate = result
    answers = [answer for _, answer, _ in transcript]
    check(any(answers) and not all(answers), f"{phase}: the oracle never changed its answer")
    check(
        abs(box_lat - anchor[0]) <= BOX_TOLERANCE_DEG and abs(box_lng - anchor[1]) <= BOX_TOLERANCE_DEG,
        f"{phase}: the bounding-box search converged to ({box_lat:.9f}, {box_lng:.9f}), "
        f"not to the published anchor {anchor} (real fix {real})",
    )
    for centre, distance in zip(centres, distances):
        expected = haversine_m(centre, anchor)
        check(
            abs(distance - expected) <= CIRCLE_TOLERANCE_M,
            f"{phase}: the circle search around {centre} converged to {distance:.4f} m; the published "
            f"anchor is {expected:.4f} m away and the real fix {haversine_m(centre, real):.4f} m",
        )
    error = haversine_m(estimate, anchor)
    check(
        error <= TRILATERATION_TOLERANCE_M,
        f"{phase}: trilateration gave {estimate}, {error:.3f} m from the published anchor {anchor}",
    )
    anchor_to_real = haversine_m(anchor, real)
    estimate_to_real = haversine_m(estimate, real)
    check(
        estimate_to_real >= anchor_to_real - TRILATERATION_TOLERANCE_M,
        f"{phase}: the attacker's estimate is {estimate_to_real:.2f} m from the real fix, "
        f"closer than the published anchor ({anchor_to_real:.2f} m)",
    )
    return (
        f"{len(transcript)} oracle queries; box -> anchor within {BOX_TOLERANCE_DEG:g} deg, circles -> anchor "
        f"within {CIRCLE_TOLERANCE_M} m, trilateration {error:.3f} m from the anchor and "
        f"{estimate_to_real:.1f} m from the real fix (anchor: {anchor_to_real:.1f} m)"
    )


def probe_suite(site, points):
    """The fixed T1a query suite: every area, limit and lost_only combination."""
    p1, p2, anchor, dummy, cadence = points
    centre = site.point(75, 75)
    areas = [None]
    areas += [
        ("box", site.box(0, 0, 150, 150)),  # the cell
        ("box", site.box(-222, -222, 372, 372)),  # the cell plus the old 0.002 degree margin
        ("box", site.box(75, 0, 150, 150)),  # north half
        ("box", site.box(0, 0, 75, 150)),  # south half
        ("box", site.box(0, 75, 150, 150)),  # east half
        ("box", site.box(0, 0, 150, 75)),  # west half
        ("box", site.around(p1, 3)),
        ("box", site.around(p2, 3)),
        ("box", site.box(-530, -530, 650, 650)),  # D and the cell
        ("box", site.box(-100, -100, 1300, 1300)),  # the cell and D2
    ]
    areas += [("circle", centre, radius) for radius in (75, 110, 1800)]
    areas += [("circle", point, radius) for point in (p1, p2) for radius in (5, 30, 60, 100, 250)]
    areas += [("circle", anchor, radius) for radius in (1, 20)]
    areas += [("circle", dummy, radius) for radius in (110, 300, 1000)]
    areas += [("circle", cadence, 1800)]
    queries = []
    for area in areas:
        for limit in (1, 2, None, 500):
            for lost_only in ((None, "false", "true") if area is None else (None, "true")):
                if area is None:
                    queries.append(with_options([], limit, lost_only))
                elif area[0] == "box":
                    queries.append(box_query(area[1], limit, lost_only))
                else:
                    queries.append(circle_query(area[1], area[2], limit, lost_only))
    return queries


def run_suite(probe, queries):
    return {query: probe.community_raw(query) for query in queries}


def t1_limit_oracle(probe):
    site = probe.site(0)
    p1, p2 = site.point(47, 47), site.point(103, 103)
    p3 = site.point(75, 225)  # the next cell east (positive control)
    dummy_point = site.point(-500, -500)
    # D2 is newer than P1 and older than P2, and outside every T1b attack
    # area: any ordering by the real last_recorded_at would move V ahead of
    # it once P2 is stored, which the suite's D2 areas would show.
    cadence_point = site.point(1200, 1200)
    check(community_cell(*p1) == community_cell(*p2) == site.cell, f"probe bug: P1 and P2 must share cell {site.cell}")
    check(community_cell(*p3) == (site.row, site.column + 1), "probe bug: P3 must be in the next cell east")
    moved = haversine_m(p1, p2)

    dummy = probe.create_device(
        probe.sybil, "S", "Probe dummy D", map_visibility="community", approximate_location=False
    )
    cadence = probe.create_device(
        probe.sybil, "S", "Probe dummy D2", map_visibility="community", approximate_location=False
    )
    victim = probe.create_device(probe.victim, "V", "Probe victim V", map_visibility="community")
    d_fix = probe.upload(dummy, dummy_point)
    v1 = probe.upload(victim, p1)
    d2_fix = probe.upload(cadence, cadence_point)

    frames = probe.drain()
    d_frames, v_frames = frames_for(frames, dummy), frames_for(frames, victim)
    check(len(d_frames) == 1, f"D's first fix: expected 1 frame, got {summary(d_frames)}")
    check_exact(d_frames[0]["pet"], d_fix, False, "D's frame")
    d2_frames = frames_for(frames, cadence)
    check(len(d2_frames) == 1, f"D2's first fix: expected 1 frame, got {summary(d2_frames)}")
    check_exact(d2_frames[0]["pet"], d2_fix, False, "D2's frame")
    check(len(v_frames) == 1, f"V's first fix: expected 1 frame, got {summary(v_frames)}")
    published = v_frames[0]["pet"]
    check(published["recorded_at"] == v1["recorded_at"], f"V's frame: recorded_at {published['recorded_at']} != P1's")
    anchor = check_approximate(published, site, v1, "V's frame")
    check(probe.find_pet(victim, site) == published, "V: the REST view differs from the frame")
    check(
        d_fix["recorded_at"] < published["recorded_at"] < d2_fix["recorded_at"],
        "probe bug: D must be older than V (the attack's premise) and D2 newer",
    )
    log(
        f"    ok  V at P1 is published at anchor {anchor} ({haversine_m(anchor, p1):.1f} m from P1); "
        "D (older) and D2 (newer) are exact"
    )

    queries = probe_suite(site, (p1, p2, anchor, dummy_point, cadence_point))
    t1a, t1b = [], []
    before = run_suite(probe, queries)
    # The attack runs while V is at P1 but is judged after T1a, so both
    # verdicts are reported even when it already fails at P1.
    attack_p1 = attempt(t1b, lambda: oracle_attack(probe, site, victim, dummy, dummy_point, "T1b at P1"))

    # Move the real fix ~80 m inside the cell, with a timestamp newer than
    # D2's.
    v2 = probe.upload(victim, p2)
    real, real_at = probe.real_fix(probe.victim, victim)
    check(
        real == p2 and real_at == v2["recorded_at"],
        f"V's own latest fix must be P2 now (the probe is vacuous otherwise): {real} at {real_at}",
    )

    def no_frame_for_p2():
        v_frames = frames_for(probe.drain(), victim)
        check(v_frames == [], f"T1a: P2 stays in V's cell, so A must receive no frame: got {summary(v_frames)}")

    attempt(t1a, no_frame_for_p2)
    after = run_suite(probe, queries)

    def noninterference():
        differing = [query for query in queries if before[query] != after[query]]
        if differing:
            query = differing[0]
            raise CheckFailed(
                f"T1a: {len(differing)} of {len(queries)} probe responses changed when V's real fix moved "
                f"{moved:.1f} m inside its cell. First: ?{urllib.parse.urlencode(query)}\n"
                f"        at P1: {before[query].decode()}\n        at P2: {after[query].decode()}"
            )
        still = probe.find_pet(victim, site)
        check(still == published, f"T1a: V's published pet changed (recorded_at included): {published} -> {still}")
        log(
            f"    ok  T1a: {len(queries)} probe responses byte-identical after V's real fix moved {moved:.1f} m "
            f"(recorded_at still {published['recorded_at']}); 0 frames"
        )

    attempt(t1a, noninterference)

    if attack_p1 is not None:
        attempt(t1b, lambda: log(f"    ok  T1b at P1: {check_attack(attack_p1, anchor, p1, 'T1b at P1')}"))
    attack_p2 = attempt(t1b, lambda: oracle_attack(probe, site, victim, dummy, dummy_point, "T1b at P2"))
    if attack_p2 is not None:
        attempt(t1b, lambda: log(f"    ok  T1b at P2: {check_attack(attack_p2, anchor, p2, 'T1b at P2')}"))

    def zero_bits():
        transcript_p1, transcript_p2 = attack_p1[0], attack_p2[0]
        check(
            [query for query, _, _ in transcript_p1] == [query for query, _, _ in transcript_p2],
            "T1b: the binary search asked different questions at P1 and P2, so some answer differed",
        )
        for (query, answer_p1, raw_p1), (_, answer_p2, raw_p2) in zip(transcript_p1, transcript_p2):
            check(
                answer_p1 == answer_p2 and raw_p1 == raw_p2,
                f"T1b: the oracle distinguishes P1 from P2 at ?{urllib.parse.urlencode(query)}: "
                f"{raw_p1.decode()} vs {raw_p2.decode()}",
            )
        log(f"    ok  T1b: {len(transcript_p1)} oracle answers identical at P1 and P2: 0 bits distinguish them")

    if attack_p1 is not None and attack_p2 is not None:
        attempt(t1b, zero_bits)

    # Positive control: a fix in the next cell changes the anchor, and the
    # same suite and attack notice.
    v3 = probe.upload(victim, p3)

    def control_frame():
        v_frames = frames_for(probe.drain(), victim)
        check(len(v_frames) == 1, f"control: a new cell must publish exactly 1 frame, got {summary(v_frames)}")
        check(v_frames[0]["pet"]["recorded_at"] == v3["recorded_at"], "control: the frame must carry P3's recorded_at")
        return check_approximate(v_frames[0]["pet"], Site(*p3), v3, "control: V's frame in the next cell")

    new_anchor = attempt(t1a, control_frame)
    control = run_suite(probe, queries)
    changed = sum(1 for query in queries if control[query] != after[query])
    attempt(
        t1a,
        lambda: check(changed > 0, "T1a control: no probe response changed although V's published anchor moved"),
    )
    if new_anchor is not None:
        attack_p3 = attempt(t1b, lambda: oracle_attack(probe, site, victim, dummy, dummy_point, "T1b control"))
        if attack_p3 is not None:
            attempt(t1b, lambda: check_attack(attack_p3, new_anchor, p3, "T1b control"))
    if not t1a and not t1b:
        log(f"    ok  positive control: V's next-cell anchor changed {changed} of {len(queries)} responses; the attack follows it")
    return [
        ("T1a", "SQL LIMIT oracle noninterference (byte-identical probe suite)", t1a),
        ("T1b", "SQL LIMIT oracle binary-search attack (box and circle, limit=1)", t1b),
    ]


def attempt(failures, run):
    """Run one check of a probe with several verdicts, recording a failure
    instead of stopping the probe. Returns run()'s result, or None."""
    try:
        return run()
    except CheckFailed as failure:
        failures.append(str(failure))
        log(f"    FAIL {failure}")
        return None


# T5, T6, T7 ----------------------------------------------------------------------


def set_tracking_mode(owner, device, mode):
    before = owner.call(200, "GET", f"/api/v1/devices/{device.id}/config")
    config = owner.call(200, "PATCH", f"/api/v1/devices/{device.id}/config", body={"tracking_mode": mode})
    check(
        config["tracking_mode"] == mode and config["config_version"] == before["config_version"] + 1,
        f"{device.name}: PATCH tracking_mode={mode} returned {config} (was {before})",
    )
    found = owner.call(200, "GET", f"/api/v1/devices/{device.id}")
    check(
        found["is_lost"] is False and found["lost_since"] is None,
        f"{device.name}: tracking_mode={mode} must not report the pet lost: {found}",
    )


def t5_live_decoupling(probe):
    site = probe.site(1)
    shared = probe.create_device(probe.victim, "V", "Probe T5 community", map_visibility="community")
    first = probe.upload(shared, site.point(60, 60))
    frames = frames_for(probe.drain(), shared)
    check(len(frames) == 1, f"{shared.name}: expected 1 frame on its first fix, got {summary(frames)}")
    published = frames[0]["pet"]
    check_approximate(published, site, first, shared.name)
    check(probe.find_pet(shared, site) == published, f"{shared.name}: the REST view differs from the frame")

    set_tracking_mode(probe.victim, shared, "live")
    frames = frames_for(probe.drain(), shared)
    check(frames == [], f"{shared.name}: switching to live sent A {summary(frames)}")
    check(probe.find_pet(shared, site) == published, f"{shared.name}: switching to live changed what A sees")
    probe.upload(shared, site.point(90, 95))  # same cell, uploaded in live cadence
    frames = frames_for(probe.drain(), shared)
    check(frames == [], f"{shared.name}: a same-cell fix in live mode sent A {summary(frames)}")
    check(
        probe.find_pet(shared, site) == published,
        f"{shared.name}: a same-cell fix in live mode changed what A sees (it must stay approximate, not lost)",
    )
    log(f"    ok  T5: {shared.name} switched to live: 0 frames, still approximate and not lost")

    hidden = probe.create_device(probe.victim, "V", "Probe T5 lost_only", map_visibility="lost_only")
    probe.upload(hidden, site.point(70, 80))
    check(probe.find_pet(hidden, site) is None, f"{hidden.name}: a lost_only pet is visible before it is lost")
    set_tracking_mode(probe.victim, hidden, "live")
    check(probe.find_pet(hidden, site) is None, f"{hidden.name}: switching to live made a lost_only pet visible")
    last = probe.upload(hidden, site.point(72, 83))
    check(probe.find_pet(hidden, site) is None, f"{hidden.name}: a fix in live mode made a lost_only pet visible")
    frames = frames_for(probe.drain(), hidden)
    check(frames == [], f"{hidden.name}: a lost_only pet in live mode sent A {summary(frames)}")
    log(f"    ok  T5: {hidden.name} switched to live and uploading: invisible, 0 frames")

    # Positive control: only an explicit lost report publishes it.
    lost = probe.victim.call(200, "POST", f"/api/v1/devices/{hidden.id}/lost")
    check(lost["is_lost"] is True and lost["lost_since"] is not None, f"POST .../lost returned {lost}")
    frames = frames_for(probe.drain(), hidden)
    check(len(frames) == 1, f"{hidden.name}: POST .../lost must send exactly 1 frame, got {summary(frames)}")
    check_exact(frames[0]["pet"], last, True, f"{hidden.name} reported lost")
    check(probe.find_pet(hidden, site) == frames[0]["pet"], f"{hidden.name}: the REST view differs from the frame")
    found = probe.victim.call(200, "DELETE", f"/api/v1/devices/{hidden.id}/lost")
    check(
        found["is_lost"] is False and found["config"]["tracking_mode"] == "normal",
        f"DELETE .../lost must clear the report and restore normal cadence: {found}",
    )
    frames = frames_for(probe.drain(), hidden)
    check(
        [m["type"] for m in frames] == ["community_pet_removed"],
        f"{hidden.name}: DELETE .../lost must send exactly 1 removal, got {summary(frames)}",
    )
    check(probe.find_pet(hidden, site) is None, f"{hidden.name}: still visible after DELETE .../lost")
    log("    ok  T5 positive control: POST .../lost -> 1 exact frame; DELETE .../lost -> 1 removal")


def t6_default_visibility(probe):
    site = probe.site(2)
    # No map_visibility and no approximate_location in the request.
    created = probe.create_device(probe.victim, "V", "Probe T6 default")
    fetched = probe.victim.call(200, "GET", f"/api/v1/devices/{created.id}")
    check(
        fetched["map_visibility"] == "lost_only" and fetched["approximate_location"] is True,
        f"GET /api/v1/devices/:id of a default device: {fetched}",
    )
    for point in (site.point(75, 75), site.point(80, 70)):
        probe.upload(created, point)
    check(probe.find_pet(created, site) is None, f"{created.name}: a default device is visible to other owners")
    for query in (circle_query(site.point(75, 75), 500), box_query(site.box(0, 0, 150, 150))):
        ids = [pet["pet_id"] for pet in pets_of(probe.community_raw(query))]
        check(created.id not in ids, f"{created.name}: visible through ?{urllib.parse.urlencode(query)}")
    frames = frames_for(probe.drain(), created)
    check(frames == [], f"{created.name}: a default device sent A {summary(frames)}")
    log("    ok  T6: a device created without map_visibility is lost_only and, after 2 fixes, invisible to A")


def t7_no_duplicate_frames(probe):
    site = probe.site(3)
    pet = probe.create_device(probe.victim, "V", "Probe T7 resting", map_visibility="community")
    # Five fixes spread over the cell, at least 35 m from its edges.
    points = [site.point(n, e) for n, e in ((40, 40), (110, 40), (110, 110), (40, 110), (75, 75))]
    fixes = [probe.upload(pet, point) for point in points]
    frames = frames_for(probe.drain(), pet)
    check(
        [m["type"] for m in frames] == ["community_pet_updated"],
        f"{pet.name}: 5 fixes in one cell must send exactly 1 frame, got {len(frames)}: {summary(frames)}",
    )
    published = frames[0]["pet"]
    check_approximate(published, site, fixes[0], pet.name)
    check(
        published["recorded_at"] == fixes[0]["recorded_at"],
        f"{pet.name}: the frame must carry the first fix's recorded_at, got {published['recorded_at']}",
    )
    batch = probe.upload_batch(pet, [site.point(60, 90), site.point(90, 60), site.point(75, 76)])
    frames = frames_for(probe.drain(), pet)
    check(frames == [], f"{pet.name}: a same-cell batch sent A {summary(frames)}")
    real, real_at = probe.real_fix(probe.victim, pet)
    check(real_at == batch[-1]["recorded_at"], f"{pet.name}: the batch did not advance the real fix ({real_at})")
    check(
        probe.find_pet(pet, site) == published,
        f"{pet.name}: 8 fixes in one cell must leave the published pet (recorded_at included) unchanged",
    )
    log(f"    ok  T7: 5 fixes plus a batch of 3 in one cell -> 1 frame; recorded_at stays {published['recorded_at']}")

    moved = probe.upload(pet, site.point(75, 225))
    frames = frames_for(probe.drain(), pet)
    check(len(frames) == 1, f"{pet.name}: a fix in the next cell must send exactly 1 frame, got {summary(frames)}")
    check_approximate(frames[0]["pet"], Site(*site.point(75, 225)), moved, f"{pet.name} in the next cell")
    log("    ok  T7 positive control: a fix in the next cell -> exactly 1 more frame")


def marker_cell(probe, rng):
    """A synthetic cell whose values cannot be mistaken for anything else in a
    response: MCC 999 is not assigned to a country, and every marker is larger
    than any configuration value. Registers the markers."""
    cell = {
        "rat": "lte_cat_m",
        "mcc": 999,
        "mnc": 99,
        "tac": rng.randrange(20_000, 65_536),
        "cell_id": rng.randrange(100_000_000, 268_435_456),
        "pci": 301,
        "earfcn": rng.randrange(100_000, 262_144),
        "rsrp": -103,
        "rsrq": -20,
        "rssi": -67,
        "sinr": -11,
        "neighbors": [
            {"earfcn": rng.randrange(100_000, 262_144), "pci": 302, "rsrp": -108, "rsrq": -22, "rssi": -72, "sinr": -14},
            {"earfcn": rng.randrange(100_000, 262_144), "pci": 303},
        ],
    }
    probe.cell_markers |= {cell["tac"], cell["cell_id"], cell["earfcn"]}
    probe.cell_markers |= {neighbor["earfcn"] for neighbor in cell["neighbors"]}
    return cell


def t8_cell_stays_private(probe):
    site = probe.site(4)
    rng = random.Random(probe.seed + 8)
    pet = probe.create_device(probe.victim, "V", "Probe T8 cell", map_visibility="community")
    own = open_listener(probe.base_url, "/api/v1/ws", probe.victim.session_token)
    token = {"Authorization": f"Bearer {pet.token}"}
    single_cell, batch_cell, late_cell = (marker_cell(probe, rng) for _ in range(3))

    def send(status, path, body, what):
        probe.check_no_cell(probe.anon.call(status, "POST", path, body=body, headers=token), what)

    def batch(fixes, cell):
        points = [{key: value for key, value in fix.items() if key != "device_id"} for fix in fixes]
        return {"device_id": pet.id, "points": points, "cell": cell}

    def no_leak_to_community(phase):
        """Every community read of the pet, its device endpoints and both
        WebSocket feeds. Returns the community frames of the pet."""
        check(probe.find_pet(pet, site) is not None, f"{phase}: A must see {pet.name} (the probe is vacuous otherwise)")
        probe.community_raw(circle_query(site.point(75, 75), 500))
        for client, reader in ((probe.anon, "anonymous"), (probe.attacker, "A")):
            reports = client.call(200, "GET", "/api/v1/community/reports", query=circle_query(site.point(75, 75), 500))
            probe.check_no_cell(reports, f"{phase}: GET /api/v1/community/reports ({reader})")
        for suffix in ("", "/latest", "/history", "/alerts", "/config"):
            path = f"/api/v1/devices/{pet.id}{suffix}"
            probe.check_no_cell(probe.victim.call(200, "GET", path), f"{phase}: GET {path}")
        frames = frames_for(probe.drain(), pet)
        own.send_text("ping")
        own_frames = own.collect_until(lambda message: message.get("type") == "pong")[:-1]
        for message in own_frames:
            probe.check_no_cell(message, f"{phase}: V's own {message.get('type')} frame")
        return frames, [message.get("type") for message in own_frames]

    try:
        first = probe.fix(pet, site.point(60, 60))
        send(201, "/api/v1/telemetry", {**first, "cell": single_cell}, "POST /api/v1/telemetry (201)")
        send(409, "/api/v1/telemetry", {**first, "cell": single_cell}, "POST /api/v1/telemetry (409)")
        fixes = [probe.fix(pet, point) for point in (site.point(70, 70), site.point(80, 80))]
        send(201, "/api/v1/telemetry/batch", batch(fixes, batch_cell), "POST /api/v1/telemetry/batch (201)")
        send(409, "/api/v1/telemetry/batch", batch(fixes, batch_cell), "POST /api/v1/telemetry/batch (409)")
        frames, own_kinds = no_leak_to_community("not lost")
        check(len(frames) == 1, f"{pet.name}: 3 fixes in one cell must send A 1 frame, got {summary(frames)}")
        check(own_kinds.count("telemetry") == 3, f"V must receive its 3 telemetry frames, got {own_kinds}")

        # The most A ever sees of a pet: its exact position while it is lost.
        probe.victim.call(200, "POST", f"/api/v1/devices/{pet.id}/lost")
        last = probe.fix(pet, site.point(85, 90))
        send(201, "/api/v1/telemetry/batch", batch([last], late_cell), "POST /api/v1/telemetry/batch (201, lost)")
        frames, _ = no_leak_to_community("lost")
        check(bool(frames), f"{pet.name}: a lost pet must send A frames (the probe is vacuous otherwise)")
        check_exact(frames[-1]["pet"], last, True, f"{pet.name} lost")
        log(f"    ok  T8: 4 stored fixes with 3 marker cells: no key or value in {len(probe.cell_markers)} markers leaked")
    finally:
        own.close()

    # Positive control: the cells were stored (newest first, one per upload
    # that stored something), and only their owner can read them.
    path = f"/api/v1/devices/{pet.id}/cells"
    read = probe.victim.call(200, "GET", path)
    expected = [
        (last["recorded_at"], late_cell),
        (fixes[-1]["recorded_at"], batch_cell),
        (first["recorded_at"], single_cell),
    ]
    empty = {"rsrp": None, "rsrq": None, "rssi": None, "sinr": None}
    stored = [
        (row["observed_at"], {key: value for key, value in row.items() if key in CELL_KEYS})
        for row in read["observations"]
    ]
    want = [
        (at, {**cell, "neighbors": [{**empty, **neighbor} for neighbor in cell["neighbors"]]}) for at, cell in expected
    ]
    check(read["count"] == 3 and stored == want, f"GET {path}: expected {want}, got {read}")
    limited = probe.victim.call(200, "GET", path, query=[("to", fixes[-1]["recorded_at"]), ("limit", "1")])
    check(
        [row["observed_at"] for row in limited["observations"]] == [fixes[-1]["recorded_at"]],
        f"GET {path}?to=&limit=1: {limited}",
    )
    probe.attacker.call(404, "GET", path)
    probe.anon.call(401, "GET", path)
    collar_read = Client(probe.base_url, pet.token)
    collar_read.call(401, "GET", path)
    log("    ok  T8 positive control: V reads its 3 observations; A -> 404, anonymous and the collar token -> 401")


# Main ------------------------------------------------------------------------------

PROBES = [
    ("T1", "SQL LIMIT oracle: noninterference (T1a) and binary-search attack (T1b)", t1_limit_oracle),
    ("T5", "tracking_mode=live is decoupled from Lost", t5_live_decoupling),
    ("T6", "new devices default to lost_only", t6_default_visibility),
    ("T7", "no duplicate frames while resting in one cell", t7_no_duplicate_frames),
    ("T8", "the serving cell of an upload stays private", t8_cell_stays_private),
]


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--base-url", default="http://localhost:8080")
    parser.add_argument("--seed", type=int, help="seed for the probe location (default: random, printed)")
    parser.add_argument(
        "--verify",
        action="store_true",
        help="exit 1 if any probe fails (default: report only, always exit 0)",
    )
    args = parser.parse_args()
    sys.stdout.reconfigure(line_buffering=True)

    probe = Probe(args)
    results = []
    try:
        probe.setup()
        for key, title, run in PROBES:
            log(f"==> {key}: {title}")
            started = time.monotonic()
            try:
                verdicts = run(probe)
                elapsed = time.monotonic() - started
                if verdicts is None:
                    results.append((key, title, None, elapsed))
                for subkey, subtitle, failures in verdicts or []:
                    results.append((subkey, subtitle, "\n      ".join(failures) or None, elapsed))
            except CheckFailed as failure:
                log(f"    FAIL {key}: {failure}")
                results.append((key, title, str(failure), time.monotonic() - started))
    except CheckFailed as failure:
        print(f"\nFAIL: setup: {failure} (--seed {probe.seed})", file=sys.stderr)
        sys.exit(1 if args.verify else 0)
    finally:
        if probe.listener is not None:
            probe.listener.close()

    failed = [result for result in results if result[2] is not None]
    log("\nSummary:")
    for key, title, failure, elapsed in results:
        log(f"  {'PASS' if failure is None else 'FAIL'}  {key}  {title} ({elapsed:.1f} s)")
    if failed:
        print(
            f"\nFAIL: {len(failed)} of {len(results)} privacy probes failed (--seed {probe.seed}):",
            file=sys.stderr,
        )
        for key, _, failure, _ in failed:
            print(f"  {key}: {failure}", file=sys.stderr)
        sys.exit(1 if args.verify else 0)
    log(f"\nPASS: all {len(results)} privacy probes succeeded (--seed {probe.seed})")


if __name__ == "__main__":
    main()
