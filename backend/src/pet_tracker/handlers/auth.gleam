//// Owner accounts and sessions: register, log in, log out, who am I (and
//// its profile update), and the demo account list of `DEMO_MODE`.

import gleam/json
import gleam/list
import pet_tracker/db
import pet_tracker/db/community as community_db
import pet_tracker/db/owners
import pet_tracker/domain/owner.{type Owner}
import pet_tracker/domain/password
import pet_tracker/domain/session_token
import pet_tracker/pubsub
import pet_tracker/web.{type Context}
import wisp.{type Request, type Response}

const invalid_credentials = "Invalid email or password"

/// `POST /api/v1/auth/register`
pub fn register(request: Request, context: Context) -> Response {
  use payload <- web.require_json(request, owner.register_decoder())
  use new <- web.require_valid(owner.validate_registration(payload))
  let token = session_token.generate()
  case
    owners.register(
      context.db,
      new,
      password.hash(new.password),
      session_token.hash(token),
    )
  {
    Ok(created) -> session_response(context, created, token, 201)
    Error(owners.EmailTaken) ->
      web.conflict("An account with this email already exists")
    Error(owners.EmailRejected) ->
      web.bad_request("email must be a valid email address")
    Error(owners.RegisterFailed(error)) -> web.database_error(error)
  }
}

/// `POST /api/v1/auth/login`
///
/// Unknown emails, wrong passwords and passwords that break the length rules
/// all get the same `401`. An unknown email still costs one full PBKDF2
/// derivation, so response times do not reveal which accounts exist.
pub fn login(request: Request, context: Context) -> Response {
  use payload <- web.require_json(request, owner.login_decoder())
  case password.validate(payload.password) {
    Error(_) -> web.error_response(401, invalid_credentials)
    Ok(candidate) ->
      case
        owners.find_credentials(
          context.db,
          owner.normalize_email(payload.email),
        )
      {
        Error(db.NotFound) -> {
          password.dummy_verify(candidate)
          web.error_response(401, invalid_credentials)
        }
        Error(error) -> web.database_error(error)
        Ok(#(found, password_hash)) ->
          case password.verify(candidate, password_hash) {
            False -> web.error_response(401, invalid_credentials)
            True -> {
              let token = session_token.generate()
              case
                owners.start_session(
                  context.db,
                  found.id,
                  session_token.hash(token),
                )
              {
                Ok(Nil) -> session_response(context, found, token, 200)
                Error(error) -> web.database_error(error)
              }
            }
          }
      }
  }
}

/// `POST /api/v1/auth/logout`: ends the presented session and clears the
/// cookie. Other sessions of the same owner stay valid.
pub fn logout(request: Request, context: Context) -> Response {
  use session <- web.require_session(request, context)
  case owners.delete_session(context.db, session.token_hash) {
    Ok(Nil) ->
      wisp.no_content()
      |> wisp.set_header(
        "set-cookie",
        session_token.clear_cookie(secure: context.cookie_secure),
      )
      |> web.no_store
    Error(error) -> web.database_error(error)
  }
}

/// `GET /api/v1/auth/me`
pub fn me(request: Request, context: Context) -> Response {
  use found <- web.require_owner(request, context)
  me_response(context, found)
}

/// `PATCH /api/v1/auth/me` with `{"community_handle": "..." | null}`.
///
/// Sets or clears the owner's optional public handle. When it changes,
/// every pet of the owner currently on the community map is re-broadcast
/// (`community_pet_updated`) so other owners' maps show the new handle.
pub fn update_me(request: Request, context: Context) -> Response {
  use current <- web.require_owner(request, context)
  use payload <- web.require_json(request, owner.profile_patch_decoder())
  use patch <- web.require_valid(owner.validate_profile_patch(payload))
  case
    owners.update_community_handle(
      context.db,
      current.id,
      patch.community_handle,
    )
  {
    Ok(updated) -> {
      case updated.community_handle == current.community_handle {
        True -> Nil
        False -> republish_pets(context, updated)
      }
      me_response(context, updated)
    }
    Error(error) -> web.database_error(error)
  }
}

/// Re-broadcast the owner's published pets after a handle change. The update
/// itself has committed, so a failed lookup only skips the broadcast.
fn republish_pets(context: Context, updated: Owner) -> Nil {
  case community_db.list_published_for_owner(context.db, updated.id) {
    Ok(pets) ->
      list.each(pets, fn(pet) {
        pubsub.publish(
          context.pubsub,
          pubsub.CommunityPetUpdated(owner_id: updated.id, pet:),
        )
      })
    Error(error) ->
      wisp.log_warning(
        "Could not re-broadcast community pets after a handle change: "
        <> describe(error),
      )
  }
}

fn describe(error: db.DbError) -> String {
  case error {
    db.NotFound -> "not found"
    db.Conflict -> "conflict"
    db.InvalidGeometry(message) -> "invalid geometry: " <> message
    db.QueryFailed(_) -> "query failed"
  }
}

fn me_response(context: Context, found: Owner) -> Response {
  json.object([
    #("owner", owner.to_json(found)),
    #("demo_mode", json.bool(context.demo_mode)),
  ])
  |> web.json_response(200)
  |> web.no_store
}

/// `GET /api/v1/auth/demo-accounts`: the seeded `@demo.local` accounts, so
/// the dashboard can offer one-click demo logins.
///
/// Exists only while `DEMO_MODE` is on (which `config` forbids in
/// production): otherwise it answers `404` without touching the database.
/// It never returns passwords; the dashboard signs in to a demo account with
/// a normal `POST /api/v1/auth/login` and the documented demo password.
pub fn demo_accounts(context: Context) -> Response {
  case context.demo_mode {
    False -> web.not_found("Not found")
    True ->
      case owners.list_demo_accounts(context.db) {
        Ok(accounts) ->
          json.object([
            #("demo_mode", json.bool(True)),
            #("accounts", json.array(accounts, owner.demo_account_to_json)),
          ])
          |> web.json_response(200)
          |> web.no_store
        Error(error) -> web.database_error(error)
      }
  }
}

/// The body and cookie of a successful register or login. The token is in
/// the body for API clients and in an `HttpOnly` cookie for browsers.
fn session_response(
  context: Context,
  found: Owner,
  token: String,
  status: Int,
) -> Response {
  json.object([
    #("owner", owner.to_json(found)),
    #("session_token", json.string(token)),
  ])
  |> web.json_response(status)
  |> wisp.set_header(
    "set-cookie",
    session_token.set_cookie(token, secure: context.cookie_secure),
  )
  |> web.no_store
}
