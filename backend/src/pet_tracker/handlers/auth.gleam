//// Owner accounts and sessions: register, log in, log out, and who am I.

import gleam/json
import pet_tracker/db
import pet_tracker/db/owners
import pet_tracker/domain/owner.{type Owner}
import pet_tracker/domain/password
import pet_tracker/domain/session_token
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
  json.object([
    #("owner", owner.to_json(found)),
    #("demo_mode", json.bool(context.demo_mode)),
  ])
  |> web.json_response(200)
  |> web.no_store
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
