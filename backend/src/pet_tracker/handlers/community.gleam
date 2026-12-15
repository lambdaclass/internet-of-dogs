//// The community pet map: other owners' pets, sanitized.

import gleam/json
import gleam/list
import gleam/option.{None, Some}
import pet_tracker/db/community as community_db
import pet_tracker/domain/community
import pet_tracker/domain/query_params
import pet_tracker/web.{type Context}
import wisp.{type Request, type Response}

/// `GET /api/v1/community/pets?lost_only=&limit=&min_lat=&max_lat=&min_lng=&max_lng=`
/// or `...?lat=&lng=&radius_m=`
///
/// Every row goes through `community.from_device_snapshot`, which re-checks
/// visibility and applies location fuzzing, and the spatial filter is then
/// applied to the projected positions, so which pets are returned never
/// depends on more than the map shows.
pub fn list(request: Request, context: Context) -> Response {
  use owner <- web.require_owner(request, context)
  use query <- web.require_valid(
    query_params.parse_community(wisp.get_query(request)),
  )
  case community_db.list_visible(context.db, owner.id, query) {
    Ok(snapshots) -> {
      let pets =
        list.filter_map(snapshots, fn(snapshot) {
          case
            community.from_device_snapshot(snapshot, context.secret_key_base)
          {
            Some(pet) ->
              case community.is_in_area(pet, query.area) {
                True -> Ok(pet)
                False -> Error(Nil)
              }
            None -> Error(Nil)
          }
        })
      json.object([#("pets", json.array(pets, community.to_json))])
      |> web.json_response(200)
    }
    Error(error) -> web.database_error(error)
  }
}
