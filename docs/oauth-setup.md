# Sign in with Google and Apple: setup guide

Owners and platform admins sign in to Internet of Dogs only with **Sign in with
Google** or **Sign in with Apple**. There are no passwords: the first sign-in
creates the account, and `POST /api/v1/auth/register` and
`POST /api/v1/auth/login` no longer exist (both answer `404`). This guide
explains how sign-in works, lists every setting, and walks through creating
the Google and Apple credentials, from a laptop to a production deployment.

The backend side is in
[backend/README.md](../backend/README.md#sign-in-with-google-and-apple); the
code is `InternetOfDogs.OAuth` (`backend/lib/internet_of_dogs/oauth.ex` and
`backend/lib/internet_of_dogs/oauth/`), `InternetOfDogsWeb.OAuthController`, and
`InternetOfDogs.DB.OAuth`. The Google Cloud Console and the Apple Developer
portal change their menus from time to time: the steps below name what each
setting is for, so look for the closest match if a label differs.

## How sign-in works

### The flow

Both providers use the OpenID Connect authorization code flow with PKCE:

1. The sign-in page (`/app` or `/admin`) asks `GET /api/v1/auth/providers`
   which providers are configured and shows a **Continue with Google** or
   **Continue with Apple** button for each.
2. The button opens `GET /api/v1/auth/oauth/<provider>/start?return_to=/app`
   (or `return_to=/admin`, or `return_to=mobile` from the mobile app, see
   [The mobile app](#the-mobile-app); `/`, the dashboard's former address, is
   taken as `/app`, and any other value is `400`). The API stores a
   single-use sign-in transaction for 10 minutes (the SHA-256 of a random
   `state`, a `nonce`, and the PKCE code verifier) and redirects (`302`) to
   the provider.
3. The user signs in at Google or Apple, which sends the browser back to the
   callback:
   - Google: `GET /api/v1/auth/oauth/google/callback?code=...&state=...`;
   - Apple: `POST /api/v1/auth/oauth/apple/callback`, an
     `application/x-www-form-urlencoded` form (`response_mode=form_post`,
     which Apple requires when it is asked for the name and email).
4. The API consumes the transaction (a `state` works once), exchanges the
   code for an `id_token` at the provider's token endpoint (with the PKCE
   verifier and the client secret), verifies the token (RS256 signature
   against the provider's published keys, issuer, audience, expiry and
   `nonce`), resolves the account (below), and starts a session.
5. It sets the HttpOnly `pt_session` cookie and redirects to `return_to`
   (`302` for Google; `303 See Other` for Apple, which turns the `POST`
   into a `GET`). A failed sign-in redirects to `return_to` (or `/app` when
   the transaction is unknown) with `?auth_error=<code>` instead, and the
   page shows a fixed message for it (see
   [Troubleshooting](#troubleshooting)). The reason is only written to the
   API log.

Every response of these routes is `cache-control: no-store`.

### The mobile app

The mobile app opens step 2 with `return_to=mobile` in the system browser
(ASWebAuthenticationSession on iOS, a Custom Tab on Android). The provider
settings are the same: Google and Apple still return to the API's callbacks
above, so no app-specific redirect URI is registered with them. What differs
is how the callback ends:

- The `state` of a mobile sign-in starts with `mobile.`, so a callback whose
  transaction is unknown (replayed, expired, forged) still reports back to
  the app instead of the web page.
- Success sets no cookie. In the same database transaction that signs in, the
  API stores a single-use code (`ptm_` and 64 hex digits; only its SHA-256,
  for 120 seconds) and redirects to
  `internetofdogs://auth/callback?code=<code>` (`302`, or `303` for Apple).
- A failure redirects to `internetofdogs://auth/callback?auth_error=<code>`
  with the same codes as the web pages.
- The app sends the code to `POST /api/v1/auth/oauth/mobile-exchange`
  (`{"code": "ptm_...", "code_verifier": "..."}`). The API deletes the code
  and starts a session in one transaction and answers `200 {"owner": ...,
  "session_token": "pts_..."}`. A used, expired, unknown or malformed code, or
  one without its verifier (below), is
  `401 {"error": "Invalid or expired sign-in code"}`. The app keeps the token
  in the Keychain (iOS) or Keystore (Android) and sends it as
  `Authorization: Bearer`.

#### PKCE between the app and the API

On Android any app can declare the `internetofdogs` scheme, so a malicious
app installed on the same phone could receive the redirect, and with it the
code. The code is therefore bound to the app that started the sign-in (PKCE,
RFC 7636). This is separate from the PKCE between the API and the provider,
which protects the provider's authorization code:

1. The app makes a random `code_verifier` (32 bytes, 43 base64url characters)
   and keeps it in memory.
2. It opens `/start?return_to=mobile&code_challenge=<challenge>&code_challenge_method=S256`,
   where the challenge is the base64url SHA-256 of the verifier. The API
   stores the challenge with the sign-in and then with its code
   (`mobile_code_challenge`, migration `018`), and never sends it to the
   provider. A challenge that is not 43 base64url characters, a method other
   than `S256`, one without the other, or either without `return_to=mobile` is
   `400`.
3. It sends the verifier with the code. The API compares its SHA-256 with the
   stored challenge in constant time. A missing or wrong verifier is the same
   `401` as an invalid code, plus a line in the API log. It does not use the
   code up, so whoever stole it cannot spoil the sign-in of the real app.

`code_challenge` is optional, so that apps from before it can still sign in,
without this protection. Once none are left, make it required for
`return_to=mobile`. A code whose sign-in had no challenge refuses a verifier
(the downgrade protection of RFC 9700, section 4.8.2).

PKCE stops another app from using the code, not from receiving the redirect:
the person's sign-in can still fail if they pick that app. It also cannot tell
that the app starting a sign-in is the real one. Verified **Android App
Links** would close both: an `https://` callback on the project's domain
instead of the custom scheme, an intent filter with `android:autoVerify="true"`,
and `/.well-known/assetlinks.json` with the SHA-256 fingerprint of the release
signing certificate, so that Android opens the link in no other app. They need
the production domain and the Play signing key, and are not implemented yet.
iOS does not need them here: ASWebAuthenticationSession hands the redirect
only to the app that opened it.

### Accounts are created and linked automatically

The id_token is resolved to an account in one database transaction:

1. **Known identity.** A provider identity (`provider` and the token's
   immutable subject, `sub`) that has signed in before signs in to the same
   account, even if its email changed at the provider. The account's own
   email never changes.
2. **Verified-email linking.** Otherwise the token must carry an email that
   the provider marks as verified (`email_verified`, which Apple sends as
   the string `"true"`). If an account already has that email (compared
   lowercased), the new identity is linked to it: the same person can use
   Google and Apple and land in one account. An unverified email never
   links to or creates anything (`auth_error=unverified_email`), so nobody
   can take over or pre-register an account with an address they do not
   control.
3. **First sign-in.** If no account has the email, a new one is created
   without a password, with the name the provider gave as display name.

An account has at most one identity per provider: a second, different
Google (or Apple) identity with the same verified email is refused with
`auth_error=account_conflict`.

### Display names and Apple Private Relay

A new account's display name is the provider's name (Google's profile name,
or the first and last name Apple posts **only on the first authorization**
of the app), trimmed, with control characters removed and cut to 60
characters. Without one it is the email's local part, else `Pet Owner`.

Apple lets users hide their address ("Hide My Email"): the id_token then
carries a random `...@privaterelay.appleid.com` address. That relay address
becomes the account's email, so it does not link to a Google account with
the user's real address, and its random local part is never used as a
name (the account is called `Pet Owner` if Apple sent no name). The admin
console's member drawer lists each account's identities with the
provider's email when it differs.

### Platform admins (`ADMIN_EMAILS`)

There is no way to choose a role while signing in. An account is a platform
admin when:

- it is **created** (first Google or Apple sign-in, or a development
  session) with an email listed in `ADMIN_EMAILS`;
- it already exists when the API starts with its email listed (promoted at
  startup, logged as `Promoted N admin account(s) from ADMIN_EMAILS`); or
- another admin promotes it from the admin console or
  `PATCH /api/v1/admin/owners/:id/role`.

Removing an email from `ADMIN_EMAILS` never demotes anyone. An existing
account that signs in is never promoted by the sign-in itself, only at the
next startup. For an Apple user who hides their email, list the Private
Relay address (shown in the admin console) or promote the account from the
console.

### Sessions

A session lasts 7 days. Its token (`pts_` and 64 hex digits) goes into the
cookie:

```text
Set-Cookie: pt_session=pts_...; HttpOnly; SameSite=Lax; Path=/; Max-Age=604800[; Secure]
```

`Secure` is added when `COOKIE_SECURE` is true (the default with
`APP_ENV=production`). Only the token's SHA-256 is stored. Signing out
(`POST /api/v1/auth/logout`) ends that session only; an admin can revoke
all of an owner's sessions.

### CSRF and replay protection

- The `state` is random (256 bits), stored only as a digest, valid for 10
  minutes, and deleted by the first callback that presents it.
- The `nonce` inside the signed id_token and the PKCE `S256` challenge bind
  the token to the sign-in that started it.
- Google's callback must also carry the `pt_oauth_tx` cookie set by
  `/start` (`HttpOnly; SameSite=Lax`, scoped to the callback path, holding
  the state digest), so a callback link crafted by someone else fails in the
  victim's browser.
- Apple's callback is a cross-site `POST`, which `SameSite=Lax` cookies
  never reach. With `COOKIE_SECURE=true`, `pt_oauth_tx` is set as
  `SameSite=None; Secure` and checked on the Apple callback too. With
  `COOKIE_SECURE=false` (plain-HTTP development) the Apple cookie is
  skipped, because browsers refuse `SameSite=None` without `Secure`; the
  single-use state, the nonce and PKCE still protect the callback.

### Provider keys (JWK Set)

The providers' public signing keys are cached for the `Cache-Control:
max-age` the provider sends (clamped to 60 s to 24 h, 1 h without one).
When an id_token names a key id (`kid`) the cache lacks, which happens when
the provider rotates its keys, the API fetches the key set again once and
retries. These forced refreshes are rate-limited to one per provider every
10 seconds, so made-up key ids cannot turn the API into a request flood
against the provider.

### Development and demo sign-in

Two sign-ins exist for local work only. Both are off by default, and the API
refuses to start in production with either switch on:

| Route | Enabled by | What it does |
| --- | --- | --- |
| `POST /api/v1/auth/demo-login` `{"email": "...@demo.local"}` | `DEMO_MODE=true` | One-click sign-in to an **existing** `@demo.local` account (the dashboard's demo buttons). Any other email is `403`; an unknown demo email is `404`; it never creates accounts. |
| `POST /api/v1/auth/dev-session` `{"email": "...", "display_name": "..."}` | `DEV_AUTH_ENABLED=true` | Signs in to the account with this email, creating it without a password if it does not exist. Used by `backend/scripts/*.py` and `host-sim vopr`, which cannot go through Google or Apple. |

`dev-session` details:

- Disabled (`DEV_AUTH_ENABLED` unset or false), or with
  `APP_ENV=production`, it answers `404 {"error": "Not found"}` before
  reading the body or touching the database.
- A browser request whose `Origin` is not this host is `403 {"error":
  "Cross-origin request rejected"}`, so another web page cannot use a local
  development server to sign a visitor in. Scripts send no `Origin`.
- The body must be JSON (`415`, `413`, `400` otherwise). `email` is
  required and normalised (trimmed, lowercased, `local@domain.tld`).
  `display_name` is optional (1 to 60 characters); without it a new account
  is named after the email's local part (or `Dev User`).
- An existing account is signed in to unchanged: its role, display name,
  community handle, devices and linked identities stay as they are. A new
  account is an admin only if its email is in `ADMIN_EMAILS`; a `role` key
  in the body is ignored.
- It answers `200` with `owner` and `session_token` in the body, sets the
  `pt_session` cookie, and is `cache-control: no-store`.

```sh
curl -X POST http://localhost:8080/api/v1/auth/dev-session \
  -H 'Content-Type: application/json' \
  -d '{"email": "me@example.com", "display_name": "Ana"}'
# 200 {"owner": {"id": "...", "email": "me@example.com", "display_name": "Ana",
#      "community_handle": null, "role": "owner", "created_at": "..."},
#      "session_token": "pts_3f9a..."}
```

## Configuration reference

The API reads these environment variables (`backend/docker-compose.yml`
passes each one through from the shell or `backend/.env`). Empty values
count as unset.

| Variable | Default | Purpose |
| --- | --- | --- |
| `PUBLIC_BASE_URL` | `http://localhost:<PORT>` outside production (`PORT` is the container port, `8080`); unset in production | The external origin of the API, which the OAuth `redirect_uri`s are built on: `<PUBLIC_BASE_URL>/api/v1/auth/oauth/google/callback` and `.../apple/callback`. An absolute `http://` or `https://` URL without a path, query, fragment, or credentials; trailing slashes are removed. Must be `https://` in production. |
| `GOOGLE_CLIENT_ID` | unset | The Google OAuth web client ID (`...apps.googleusercontent.com`). Set together with `GOOGLE_CLIENT_SECRET`, or neither. |
| `GOOGLE_CLIENT_SECRET` | unset | The web client's secret. Never logged. |
| `APPLE_CLIENT_ID` | unset | The **Services ID** identifier (for example `com.example.internetofdogs.web`), not the App ID. The four `APPLE_*` variables are all set or all unset. |
| `APPLE_TEAM_ID` | unset | The 10-character Apple Developer Team ID. |
| `APPLE_KEY_ID` | unset | The 10-character Key ID of the Sign in with Apple key. |
| `APPLE_PRIVATE_KEY` | unset | That key's `.p8` file: the PEM text, the PEM on one line with newlines written as `\n`, or the whole PEM base64-encoded on one line. It must be a P-256 key (`PRIVATE KEY` or `EC PRIVATE KEY`). The API signs a fresh 5-minute ES256 client secret with it for every token request. Never logged. |
| `ADMIN_EMAILS` | unset | Comma-separated emails of the platform admins (see [above](#platform-admins-admin_emails)). |
| `COOKIE_SECURE` | `true` with `APP_ENV=production`, else `false` | Adds `Secure` to the session cookie and enables the Apple `pt_oauth_tx` cookie. Needs HTTPS. |
| `APP_ENV` | `development` | `production` turns on the startup checks below. |
| `SECRET_KEY_BASE` | insecure development value (Compose) | Keys the community map's location fuzzing; production requires a strong one. |
| `DEMO_MODE` | `false` | Enables `GET /api/v1/auth/demo-accounts` and `POST /api/v1/auth/demo-login`. Development only. |
| `DEV_AUTH_ENABLED` | `false` | Enables `POST /api/v1/auth/dev-session`. Development only. |
| `GOOGLE_OIDC_BASE_URL` / `APPLE_OIDC_BASE_URL` | unset | Test-only overrides that point a provider's endpoints at `<base>/authorize`, `/token`, `/jwks` with issuer `<base>` (the fake provider of `backend/scripts/verify_oauth.py`). Never set them for real providers. |

`GET /api/v1/auth/providers` reports the result, for example
`{"providers": ["google", "apple"], "demo_mode": false, "dev_auth_enabled": false}`.

An invalid value stops the API at startup with exit status 1 and
`Invalid configuration: <reason>`, for example
`GOOGLE_CLIENT_SECRET must be set together with GOOGLE_CLIENT_ID`,
`APPLE_TEAM_ID must be set together with APPLE_CLIENT_ID, APPLE_KEY_ID, APPLE_PRIVATE_KEY (Sign in with Apple needs all four)`,
`APPLE_PRIVATE_KEY must be a P-256 private key in PEM format (...)`, or
`PUBLIC_BASE_URL must be an absolute http:// or https:// URL without a path, query, fragment or credentials, got: ...`.

### Production startup checks

With `APP_ENV=production` the API refuses to start, with the first matching
message, when:

1. `SECRET_KEY_BASE` is unset, shorter than 32 characters, or the
   development value in `docker-compose.yml`;
2. `DEMO_MODE=true`: `DEMO_MODE must not be enabled when APP_ENV=production`;
3. `DEV_AUTH_ENABLED=true`:
   `DEV_AUTH_ENABLED must not be enabled when APP_ENV=production`;
4. `GOOGLE_OIDC_BASE_URL` or `APPLE_OIDC_BASE_URL` is set:
   `GOOGLE_OIDC_BASE_URL must not be set when APP_ENV=production` (or
   `APPLE_...`);
5. neither Google nor Apple is configured:
   `At least one OAuth provider (Google or Apple) must be configured when APP_ENV=production`;
6. `PUBLIC_BASE_URL` is unset or not `https://`:
   `PUBLIC_BASE_URL must be set to an https:// URL when APP_ENV=production`.

So a production deployment always has at least one real provider, an HTTPS
origin, secure cookies (unless `COOKIE_SECURE=false` is set explicitly),
and no development sign-in.

## Set up Sign in with Google

You need a Google account and a Google Cloud project. The examples use
`https://pets.example.com` as the production origin; replace it with yours.

1. **Create or pick a project** in the
   [Google Cloud Console](https://console.cloud.google.com/).
2. **Configure the OAuth consent screen** (in recent consoles, under
   **Google Auth Platform**: Branding, Audience, Data access):
   - App name, user support email, and developer contact email.
   - Audience **External** (any Google account), unless every user is in
     your Google Workspace organization.
   - Authorized domain: your production domain (`example.com`).
   - Scopes: the API only asks for `openid`, `email` and `profile`, which
     are non-sensitive scopes.
   - While the app is in **Testing**, only the test users you list can sign
     in. Publish it to production before real users sign in.
3. **Create the OAuth client**: **Credentials** (or **Clients**) →
   **Create credentials** → **OAuth client ID** → application type
   **Web application**.
   - **Authorized JavaScript origins**: `https://pets.example.com`, plus
     `http://localhost:8080` for local development. The sign-in is a
     server-side redirect flow, so the origins are not strictly needed, but
     they document which sites use the client.
   - **Authorized redirect URIs**, exactly `PUBLIC_BASE_URL` followed by
     the callback path (same scheme, host and port, no trailing slash):
     - `https://pets.example.com/api/v1/auth/oauth/google/callback`
     - `http://localhost:8080/api/v1/auth/oauth/google/callback` (local
       development; Google accepts `http://localhost`)
   - Create it and copy the **Client ID** and **Client secret**. Changes to
     the redirect URIs can take a few minutes to apply.
4. **Configure the API**:

   ```sh
   GOOGLE_CLIENT_ID=1234567890-abc.apps.googleusercontent.com
   GOOGLE_CLIENT_SECRET=GOCSPX-...
   PUBLIC_BASE_URL=https://pets.example.com   # optional locally
   ```

5. **Restart the API** and check that `GET /api/v1/auth/providers` lists
   `"google"`. The sign-in page now shows **Continue with Google**; Google
   always shows its account chooser (`prompt=select_account`).

## Set up Sign in with Apple

You need a paid Apple Developer Program membership. Apple only accepts
`https://` Return URLs on a real domain (not `localhost` or an IP address),
so test locally through a tunnel (see
[Testing Apple locally](#testing-apple-locally-through-a-tunnel)).

1. **Find your Team ID**: the 10-character identifier shown in the Apple
   Developer account's membership details (and at the top right of
   **Certificates, Identifiers & Profiles**). This is `APPLE_TEAM_ID`.
2. **Create (or reuse) an App ID** with Sign in with Apple:
   **Certificates, Identifiers & Profiles** → **Identifiers** → **+** →
   **App IDs** → type **App**. Give it a description and an explicit Bundle
   ID (for example `com.example.internetofdogs`), enable the **Sign in with
   Apple** capability, and register it. It becomes the primary App ID the
   web sign-in is grouped under.
3. **Create a Services ID** (the web client): **Identifiers** → **+** →
   **Services IDs**. Description `Internet of Dogs web`, identifier for example
   `com.example.internetofdogs.web`. This identifier is `APPLE_CLIENT_ID`.
   Register it, open it again, enable **Sign in with Apple**, and
   **Configure**:
   - **Primary App ID**: the App ID from step 2.
   - **Domains and Subdomains**: `pets.example.com` (no scheme, no path).
   - **Return URLs**: `https://pets.example.com/api/v1/auth/oauth/apple/callback`
     (exactly `PUBLIC_BASE_URL` followed by the callback path).
   - Save, then **Continue** and **Save** the Services ID.
   - **Domain verification:** if the portal asks you to prove you control
     the domain by serving an `apple-developer-domain-association.txt` file
     under `/.well-known/`, serve that file from your reverse proxy: the API
     only serves `/`, `/app`, `/admin`, `/static/*`, `/health` and `/api/*`,
     and answers `404` for every other path.
4. **Create a key**: **Keys** → **+**. Name it, enable **Sign in with
   Apple**, **Configure** it with the primary App ID from step 2, then
   **Continue** and **Register**. Download the key file
   (`AuthKey_<KEYID>.p8`): Apple lets you download it only once, so store
   it in your secret manager. The 10-character **Key ID** is
   `APPLE_KEY_ID`. One key can serve several Services IDs; revoking it
   stops Apple sign-in until a new key is configured.
5. **Format `APPLE_PRIVATE_KEY`.** The `.p8` file is a multi-line PEM, which
   most `.env` files and CI secrets cannot hold as is. Any of these works:

   ```sh
   # Base64 of the whole PEM on one line (simplest for .env files and CI secrets):
   APPLE_PRIVATE_KEY="$(base64 < AuthKey_ABCDE12345.p8 | tr -d '\n')"

   # The PEM on one line with literal \n escapes:
   APPLE_PRIVATE_KEY="$(awk '{printf "%s\\n", $0}' AuthKey_ABCDE12345.p8)"

   # Or the PEM text itself, when your tooling preserves newlines
   # (for example a Docker secret read into the variable).
   ```

   The API checks at startup that it is a P-256 private key and refuses to
   start otherwise.
6. **Configure the API**:

   ```sh
   APPLE_CLIENT_ID=com.example.internetofdogs.web
   APPLE_TEAM_ID=ABCDE12345
   APPLE_KEY_ID=KEY1234567
   APPLE_PRIVATE_KEY=LS0tLS1CRUdJTiBQUklWQVRFIEtFWS0tLS0t...
   PUBLIC_BASE_URL=https://pets.example.com
   COOKIE_SECURE=true   # the default with APP_ENV=production
   ```

7. **Restart the API** and check that `GET /api/v1/auth/providers` lists
   `"apple"`. The sign-in page now shows **Continue with Apple**.

Apple sends the user's name only the first time they authorize the app. If
an account was created without it (for example after the database was
reset), the user can remove the app under **Sign in with Apple** in their
Apple Account settings and sign in again to share the name once more.

### Testing Apple locally through a tunnel

Expose the local API on a public HTTPS hostname with a tunnel, for example
[Cloudflare Tunnel](https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/)
or [ngrok](https://ngrok.com/docs/):

```sh
cloudflared tunnel --url http://localhost:8080   # prints https://<random>.trycloudflare.com
# or
ngrok http 8080                                  # prints https://<random>.ngrok-free.app
```

Then:

1. Add the tunnel's hostname to the Services ID's **Domains and
   Subdomains**, and `https://<tunnel-host>/api/v1/auth/oauth/apple/callback`
   to its **Return URLs** (and the Google callback on the same host to the
   Google client if you test both).
2. Start the API with that origin and secure cookies (the browser talks
   HTTPS to the tunnel):

   ```sh
   cd backend
   PUBLIC_BASE_URL=https://<tunnel-host> COOKIE_SECURE=true \
   APPLE_CLIENT_ID=... APPLE_TEAM_ID=... APPLE_KEY_ID=... \
   APPLE_PRIVATE_KEY="$(base64 < AuthKey_ABCDE12345.p8 | tr -d '\n')" \
     docker compose up --build -d --wait
   ```

3. Open `https://<tunnel-host>/app`, not `http://localhost:8080`: the sign-in
   cookies belong to the host the browser uses.

Quick tunnels get a new hostname on every start, so a named tunnel or a
reserved domain saves re-registering the Return URL each time. The tunnel
must pass the browser's `Host` header through unchanged (see
[Troubleshooting](#troubleshooting)).

## Example configurations

### Production

The API listens on plain HTTP (port 8080 in the container). Put a TLS
reverse proxy (Caddy, nginx, a cloud load balancer) in front of it that:

- serves `https://pets.example.com` and forwards `/app`, `/admin`,
  `/static/*`, `/api/*` and `/health` to the API (`/` too, which redirects to
  `/app`, unless the proxy serves the [website](../website/README.md) there);
- passes the original `Host` header through (cookie-authenticated writes
  and WebSocket upgrades compare the browser's `Origin` with `Host`);
- appends the client's address to `X-Forwarded-For`: sign-in is rate limited
  by address. With more than one proxy, set `TRUSTED_PROXY_COUNT` to how many
  append to it (`1` by default in production);
- allows `POST` bodies of at least 64 KiB on the Apple callback and
  WebSocket upgrades on `/api/v1/ws` and `/api/v1/devices/:id/ws`.

`backend/.env` (read by `docker compose` in `backend/`; keep it out of
version control):

```sh
APP_ENV=production
SECRET_KEY_BASE=<output of: openssl rand -hex 32>
POSTGRES_PASSWORD=<a strong database password>
PUBLIC_BASE_URL=https://pets.example.com

# At least one provider is required in production.
GOOGLE_CLIENT_ID=1234567890-abc.apps.googleusercontent.com
GOOGLE_CLIENT_SECRET=GOCSPX-...
APPLE_CLIENT_ID=com.example.internetofdogs.web
APPLE_TEAM_ID=ABCDE12345
APPLE_KEY_ID=KEY1234567
APPLE_PRIVATE_KEY=LS0tLS1CRUdJTiBQUklWQVRFIEtFWS0tLS0t...

# The first operator; their first sign-in creates them as an admin.
ADMIN_EMAILS=ops@example.com

# COOKIE_SECURE defaults to true with APP_ENV=production.
# Never set DEMO_MODE, DEV_AUTH_ENABLED, GOOGLE_OIDC_BASE_URL or
# APPLE_OIDC_BASE_URL here: the API refuses to start with them.
```

```sh
cd backend
docker compose up --build -d --wait
curl -s https://pets.example.com/api/v1/auth/providers
# {"providers":["google","apple"],"demo_mode":false,"dev_auth_enabled":false}
```

The same variables can go in a Compose override file instead, for example
`docker-compose.prod.yml` used with
`docker compose -f docker-compose.yml -f docker-compose.prod.yml up -d`:

```yaml
services:
  api:
    environment:
      APP_ENV: production
      PUBLIC_BASE_URL: https://pets.example.com
      GOOGLE_CLIENT_ID: 1234567890-abc.apps.googleusercontent.com
      GOOGLE_CLIENT_SECRET: ${GOOGLE_CLIENT_SECRET}
      ADMIN_EMAILS: ops@example.com
    ports: !override
      - "127.0.0.1:8080:8080"   # only the reverse proxy reaches the API
```

### Local development with Google

```sh
cd backend
GOOGLE_CLIENT_ID=... GOOGLE_CLIENT_SECRET=... docker compose up --build -d --wait
```

`PUBLIC_BASE_URL` defaults to `http://localhost:8080`, which matches the
local redirect URI registered in step 3 of the Google setup. With another
host port (`API_PORT=18080`), set `PUBLIC_BASE_URL=http://localhost:18080`
and register `http://localhost:18080/api/v1/auth/oauth/google/callback`
too. Open the page on the same origin as `PUBLIC_BASE_URL`
(`http://localhost:8080`, not `http://127.0.0.1:8080`).

### Local demo and scripts, without any provider

```sh
cd backend
DEMO_MODE=true DEV_AUTH_ENABLED=true docker compose up --build -d --wait
python3 scripts/simulate_community.py
```

The simulator creates the `@demo.local` accounts through
`POST /api/v1/auth/dev-session`, and the sign-in page offers them as
one-click demo logins (`POST /api/v1/auth/demo-login`). The other scripts
(`simulate_collar.py`, `privacy_probe.py`, `verify_deliveries.py`,
`verify_admin.py`) and `host-sim vopr` also sign in through
`dev-session`, so start the stack with `DEV_AUTH_ENABLED=true` for them;
they fail with a hint to do so when it answers `404`. The full demo script
is [docs/live-demo.md](live-demo.md).

## Verifying the setup

1. `curl -s http://localhost:8080/api/v1/auth/providers` lists the
   configured providers.
2. `curl -si 'http://localhost:8080/api/v1/auth/oauth/google/start?return_to=/app'`
   answers `302` with a `location` at the provider whose `redirect_uri`
   parameter must be exactly a redirect URI registered with the provider.
3. Sign in from the browser: the page returns signed in, and
   `GET /api/v1/auth/me` (sent by the page with the cookie) shows the
   account. Check `role` for the emails in `ADMIN_EMAILS`.
4. Watch the API log for failures: `docker compose logs -f api` prints
   `Google sign-in failed: <reason>` or `Apple sign-in failed: <reason>`
   (the reason never contains a code, token or secret).

Without real credentials, `backend/scripts/verify_oauth.py` runs a fake
OpenID provider for both Google and Apple and checks the whole flow end to
end (PKCE, state, nonce, the Apple ES256 client secret, verified-email
linking, Private Relay names, replay and tampering, key rotation, the
`ADMIN_EMAILS` bootstrap, `dev-session` and `demo-login`, and the mobile
handoff with the app's PKCE); its
docstring has the exact commands, and CI runs it on every pull request.

## Troubleshooting

### `?auth_error=<code>` after a sign-in

| Code | Meaning | What to check |
| --- | --- | --- |
| `cancelled` | The user declined at the provider (Google `access_denied`, Apple `user_cancelled_authorize`). | Nothing to fix; sign in again. |
| `invalid_state` | The callback's `state` was missing, unknown, expired (older than 10 minutes), already used, started for the other provider, or (Google, and Apple with `COOKIE_SECURE=true`) the `pt_oauth_tx` cookie was missing or belonged to another sign-in. | Start again from the sign-in page; do not reload or bookmark callback URLs. Open the app on the same origin as `PUBLIC_BASE_URL`: the cookie set by `/start` on `http://127.0.0.1:8080` is not sent to a callback on `http://localhost:8080`. With `COOKIE_SECURE=true` over plain HTTP the browser drops the `Secure` cookie; use HTTPS or `COOKIE_SECURE=false` locally. |
| `unverified_email` | The id_token had no email, or the provider did not mark it verified. No account was created or linked. | Use a Google or Apple account with a verified email address. |
| `account_conflict` | The account with this email already has a different identity of the same provider (one per provider), or the account changed during the sign-in. | Sign in with the identity already linked (the admin console lists it), or have an admin sort out the duplicate. |
| `provider_error` | Anything else: the token exchange failed, the id_token failed verification (signature, issuer, audience, expiry, nonce), the provider's keys could not be fetched, the provider returned another error, or the database refused the account. | Read the reason in the API log (`<Provider> sign-in failed: ...`); the rows below cover the usual ones. |

### Other problems

| Symptom | Fix |
| --- | --- |
| Google shows `Error 400: redirect_uri_mismatch` | The `redirect_uri` the API sent (`PUBLIC_BASE_URL` + `/api/v1/auth/oauth/google/callback`) is not registered exactly (scheme, host, port, no trailing slash). Fix `PUBLIC_BASE_URL` or the client's **Authorized redirect URIs**, and allow a few minutes. |
| Apple shows `invalid_client` or an invalid `redirect_uri` error before the sign-in form | `APPLE_CLIENT_ID` must be the **Services ID**, with Sign in with Apple enabled, and the Return URL must be registered exactly, on `https://`. |
| Log: `sign-in failed: {:token_exchange, {:http_status, 400, "invalid_client"}}` (or `401`) | The provider refused the client: a wrong `GOOGLE_CLIENT_SECRET`; for Apple a wrong `APPLE_CLIENT_ID`, `APPLE_TEAM_ID`, `APPLE_KEY_ID` or key, or a revoked key. |
| Log: `sign-in failed: {:token_exchange, {:http_status, 400, "invalid_grant"}}` | The code was already used or expired, or the `redirect_uri` differs from the one registered (check `PUBLIC_BASE_URL`). Start the sign-in again. |
| Log: `{:id_token, :wrong_audience}` | The client ID the token was issued to is not `GOOGLE_CLIENT_ID` / `APPLE_CLIENT_ID`. |
| Log: `{:id_token, :expired}` or `:issued_in_future` | The server clock is off by more than a minute: enable NTP on the host. |
| Log: `{:id_token, :unknown_kid}` or a `{:jwks, ...}` / `:jwks_unavailable` reason | The API could not get the provider's current signing keys. Check outbound HTTPS from the API container to `www.googleapis.com` / `appleid.apple.com`. After a key rotation the API refreshes the keys once, at most once every 10 seconds per provider; a sign-in within those 10 seconds of a failed refresh gets `provider_error`, so retry a little later. |
| `404 {"error": "OAuth provider is not configured"}` from `/start` or a callback | That provider's variables are not set (or the API was not restarted). Check `GET /api/v1/auth/providers`. |
| `400 {"error": "return_to must be /app, /admin or mobile"}` | `/start` only returns to the dashboard, the admin console, or the mobile app. |
| `400 {"error": "code_challenge must be 43 base64url characters, with code_challenge_method=S256"}` or `"code_challenge is only for return_to=mobile"` | A client sent a malformed PKCE challenge to `/start`, or sent one for a web sign-in. See [PKCE between the app and the API](#pkce-between-the-app-and-the-api). |
| The mobile app says "Invalid or expired sign-in code" (`401` from `mobile-exchange`) | The code was already exchanged or is older than 120 seconds: start the sign-in again. If the API log says `Mobile sign-in code refused: missing or wrong code_verifier`, the code came from a sign-in that this app did not start. |
| `429 {"error": "Too many requests, try again later"}` when signing in | One address sent more than `AUTH_REQUESTS_PER_MINUTE` (300) sign-in requests in a minute: wait `Retry-After` seconds and reload. If every user gets it, the API sees one address for all of them: make the proxy append to `X-Forwarded-For`, and check `TRUSTED_PROXY_COUNT`. |
| Signed in, but the page shows the sign-in screen again | The browser did not keep the `pt_session` cookie: `COOKIE_SECURE=true` on a plain-HTTP origin (use HTTPS, or `COOKIE_SECURE=false` for local HTTP), or the page is opened on another host than `PUBLIC_BASE_URL`. |
| `403 {"error": "Cross-origin request rejected"}` on every change behind a proxy or tunnel | The proxy rewrites the `Host` header. Forward the original `Host` (nginx: `proxy_set_header Host $host;`). |
| The API exits with `Invalid configuration: At least one OAuth provider (Google or Apple) must be configured when APP_ENV=production` | Configure Google, Apple, or both. Production has no other sign-in. |
| The API exits with `Invalid configuration: PUBLIC_BASE_URL must be set to an https:// URL when APP_ENV=production` | Set `PUBLIC_BASE_URL=https://<your domain>` (the origin users open, without a path). |
| The API exits with `Invalid configuration: APPLE_PRIVATE_KEY must be a P-256 private key in PEM format ...` | Pass the `.p8` file as described in step 5 of the Apple setup. A test key made with macOS LibreSSL may use explicit curve parameters, which Erlang/OTP cannot read: create it with `-pkeyopt ec_param_enc:named_curve`, or with `python3 scripts/verify_oauth.py --write-apple-key <file>`. |
| An Apple user is not an admin although their email is in `ADMIN_EMAILS` | They chose "Hide My Email": the account's email is the `@privaterelay.appleid.com` address. List that address, or promote the account from the admin console. |
| `POST /api/v1/auth/dev-session` answers `404` | Start the API with `DEV_AUTH_ENABLED=true` (never in production). |
| `POST /api/v1/auth/register` or `/api/v1/auth/login` answers `404` | Password accounts were removed: sign in with Google or Apple, or locally with `dev-session`. Accounts created with a password before keep their data and sign in with Google or Apple using the same verified email (the identity is linked automatically). |
