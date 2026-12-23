defmodule InternetOfDogsWeb.AdminController do
  @moduledoc """
  The platform admin API, `/api/v1/admin/*`: fleet-wide observability and
  audited support actions for platform operators.

  Every route requires a platform admin (`InternetOfDogsWeb.Auth.require_admin/1`:
  `401` without a valid owner session, `403 Admin access required` for an
  owner who is not an admin, and the cross-origin `403` for cookie
  authenticated writes), checked before anything else is read, path ids
  included. Every response, errors and `405`s included, is `cache-control:
  no-store`: these responses carry other people's emails and exact collar
  positions.

  The owner routes (`/api/v1/devices`, `/api/v1/community/pets`,
  `/api/v1/ws`) are unaffected: admins get no extra visibility there.
  """

  use Phoenix.Controller, formats: [:json]

  alias InternetOfDogs.{Context, DeliveryWorker, Events}
  alias InternetOfDogs.DB.Admin, as: AdminDB
  alias InternetOfDogs.DB.{CellObservations, CommunityReports, Devices}

  alias InternetOfDogs.Domain.{
    Admin,
    CellObservation,
    CommunityReport,
    Device,
    Owner,
    QueryParams,
    Time
  }

  alias InternetOfDogsWeb.{Auth, Guards, JsonBody, LinkedReports, Responses}

  @doc "`GET /api/v1/admin/overview`"
  def overview(conn, _params) do
    conn = Responses.no_store(conn)

    with {:ok, _admin} <- Auth.require_admin(conn) do
      case AdminDB.overview(Time.now()) do
        {:ok, overview} -> Responses.json(conn, 200, Admin.overview_to_json(overview))
        {:error, error} -> Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc "`GET /api/v1/admin/owners?q=&role=&limit=&offset=`"
  def owners(conn, _params) do
    conn = Responses.no_store(conn)

    with {:ok, _admin} <- Auth.require_admin(conn),
         {:ok, query} <-
           Guards.valid(conn, Admin.parse_owners_query(Guards.query_params(conn))) do
      case AdminDB.list_owners(query, Time.now()) do
        {:ok, %{owners: owners, total: total}} ->
          items = Enum.map(owners, &Admin.owner_summary_to_json/1)

          Responses.json(
            conn,
            200,
            Admin.page_to_json("owners", items, total, query.limit, query.offset)
          )

        {:error, error} ->
          Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc "`GET /api/v1/admin/owners/:id`"
  def owner(conn, %{"id" => raw_id}) do
    conn = Responses.no_store(conn)

    with {:ok, _admin} <- Auth.require_admin(conn),
         {:ok, id} <- Guards.uuid(conn, raw_id, "Owner id") do
      case AdminDB.get_owner_detail(id, Time.now()) do
        {:ok, detail} -> Responses.json(conn, 200, Admin.owner_detail_to_json(detail))
        {:error, :not_found} -> Responses.not_found(conn, "Owner not found")
        {:error, error} -> Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc """
  `PATCH /api/v1/admin/owners/:id/role` with `{"role": "owner" | "admin"}`.

  `409 Cannot remove the last admin account` when demoting the only admin
  (an admin may demote themselves while another admin remains); `403` if
  the acting admin was demoted in the meantime. Setting the current role
  again succeeds without an audit entry.
  """
  def update_owner_role(conn, %{"id" => raw_id}) do
    conn = Responses.no_store(conn)

    with {:ok, admin} <- Auth.require_admin(conn),
         {:ok, id} <- Guards.uuid(conn, raw_id, "Owner id"),
         {:ok, conn, payload} <- JsonBody.read(conn, &Admin.decode_role_patch/1),
         {:ok, patch} <- Guards.valid(conn, Admin.validate_role_patch(payload)) do
      case AdminDB.set_owner_role(admin, id, patch.role) do
        {:ok, updated} ->
          Responses.json(conn, 200, Jason.OrderedObject.new([{"owner", Owner.to_json(updated)}]))

        {:error, :last_admin} ->
          Responses.conflict(conn, "Cannot remove the last admin account")

        {:error, :forbidden} ->
          Responses.error(conn, 403, "Admin access required")

        {:error, :not_found} ->
          Responses.not_found(conn, "Owner not found")

        {:error, error} ->
          Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc """
  `POST /api/v1/admin/owners/:id/revoke-sessions`: signs the owner out
  everywhere (every session token stops working at once).
  """
  def revoke_owner_sessions(conn, %{"id" => raw_id}) do
    conn = Responses.no_store(conn)

    with {:ok, admin} <- Auth.require_admin(conn),
         {:ok, id} <- Guards.uuid(conn, raw_id, "Owner id") do
      case AdminDB.revoke_owner_sessions(admin, id) do
        {:ok, result} ->
          Responses.json(
            conn,
            200,
            Jason.OrderedObject.new([
              {"owner_id", result.owner_id},
              {"revoked_sessions", result.revoked_sessions}
            ])
          )

        {:error, :not_found} ->
          Responses.not_found(conn, "Owner not found")

        {:error, error} ->
          Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc """
  `GET /api/v1/admin/devices?q=&owner_id=&status=&battery_tier=&lost_only=&limit=&offset=`
  """
  def devices(conn, _params) do
    conn = Responses.no_store(conn)

    with {:ok, _admin} <- Auth.require_admin(conn),
         {:ok, query} <-
           Guards.valid(conn, Admin.parse_devices_query(Guards.query_params(conn))) do
      case AdminDB.list_devices(query, Time.now()) do
        {:ok, %{devices: devices, total: total}} ->
          items = Enum.map(devices, &Admin.device_summary_to_json/1)

          Responses.json(
            conn,
            200,
            Admin.page_to_json("devices", items, total, query.limit, query.offset)
          )

        {:error, error} ->
          Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc "`GET /api/v1/admin/devices/:id`"
  def device(conn, %{"id" => raw_id}) do
    conn = Responses.no_store(conn)

    with {:ok, _admin} <- Auth.require_admin(conn),
         {:ok, id} <- Guards.uuid(conn, raw_id, "Device id") do
      case AdminDB.get_device_detail(id, Time.now()) do
        {:ok, detail} -> Responses.json(conn, 200, Admin.device_detail_to_json(detail))
        {:error, :not_found} -> Responses.not_found(conn, "Device not found")
        {:error, error} -> Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc """
  `GET /api/v1/admin/devices/:id/cells?from=&to=&limit=`: the cells any
  device reported, newest first.
  """
  def device_cells(conn, %{"id" => raw_id}) do
    conn = Responses.no_store(conn)

    with {:ok, _admin} <- Auth.require_admin(conn),
         {:ok, id} <- Guards.uuid(conn, raw_id, "Device id"),
         {:ok, query} <- Guards.valid(conn, QueryParams.parse_history(Guards.query_params(conn))) do
      with :ok <- Devices.ensure_exists(id),
           {:ok, observations} <- CellObservations.list(id, query) do
        Responses.json(conn, 200, CellObservation.list_to_json(id, observations))
      else
        {:error, :not_found} -> Responses.not_found(conn, "Device not found")
        {:error, error} -> Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc """
  `GET /api/v1/admin/cells?q=&rat=&device_id=&limit=&offset=`: the cells
  collars reported, grouped by identity, the most recently seen first.
  """
  def cells(conn, _params) do
    conn = Responses.no_store(conn)

    with {:ok, _admin} <- Auth.require_admin(conn),
         {:ok, query} <- Guards.valid(conn, Admin.parse_cells_query(Guards.query_params(conn))) do
      case AdminDB.list_cells(query) do
        {:ok, page} -> Responses.json(conn, 200, Admin.cells_page_to_json(page, query))
        {:error, error} -> Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc """
  `GET /api/v1/admin/cells/:rat/:mcc/:mnc/:tac/:cell_id?limit=`: one cell, the
  collars that reported it and its newest `limit` observations.
  """
  def cell(conn, %{"rat" => rat, "mcc" => mcc, "mnc" => mnc, "tac" => tac, "cell_id" => cell_id}) do
    conn = Responses.no_store(conn)

    with {:ok, _admin} <- Auth.require_admin(conn),
         {:ok, key} <- Guards.valid(conn, Admin.parse_cell_key(rat, mcc, mnc, tac, cell_id)),
         {:ok, query} <-
           Guards.valid(conn, Admin.parse_cell_detail_query(Guards.query_params(conn))) do
      case AdminDB.get_cell_detail(key, query.limit) do
        {:ok, detail} -> Responses.json(conn, 200, Admin.cell_detail_to_json(detail))
        {:error, :not_found} -> Responses.not_found(conn, "Cell not found")
        {:error, error} -> Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc """
  `DELETE /api/v1/admin/devices/:id/lost`: clears a lost report on the
  owner's behalf, with the rules (and live updates) of the owner's own
  `DELETE /api/v1/devices/:id/lost`, linked Lost & Found reports
  included. `changed` is `false` when the pet was
  not lost (nothing changed, nothing audited).
  """
  def clear_device_lost(conn, %{"id" => raw_id}) do
    conn = Responses.no_store(conn)

    with {:ok, admin} <- Auth.require_admin(conn),
         {:ok, id} <- Guards.uuid(conn, raw_id, "Device id") do
      case AdminDB.clear_device_lost(admin, id, Time.now(), Context.get().secret_key_base) do
        {:ok, cleared} ->
          publish_cleared(cleared)
          LinkedReports.resolve(cleared.after.id)

          Responses.json(
            conn,
            200,
            Jason.OrderedObject.new([
              {"device", Device.to_json(cleared.after)},
              {"changed", cleared.before != cleared.after}
            ])
          )

        {:error, :not_found} ->
          Responses.not_found(conn, "Device not found")

        {:error, error} ->
          Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  # The committed change reaches the owner's live feeds (`device_updated`,
  # then `config_updated` if the cadence reverted) and other owners'
  # community maps, exactly as when the owner clears the report. Legacy
  # ownerless devices have no feed and are never published.
  defp publish_cleared(%{owner_id: nil}), do: :ok

  defp publish_cleared(%{owner_id: owner_id, before: before, after: changed} = cleared) do
    if before != changed, do: Events.publish({:device_updated, owner_id, changed})

    if before.config != changed.config,
      do: Events.publish({:config_updated, owner_id, changed.config})

    Events.publish_community(owner_id, changed.id, cleared.community)
  end

  @doc "`GET /api/v1/admin/deliveries?status=&channel=&limit=&offset=`"
  def deliveries(conn, _params) do
    conn = Responses.no_store(conn)

    with {:ok, _admin} <- Auth.require_admin(conn),
         {:ok, query} <-
           Guards.valid(conn, Admin.parse_deliveries_query(Guards.query_params(conn))) do
      case AdminDB.list_deliveries(query) do
        {:ok, %{deliveries: deliveries, total: total}} ->
          items = Enum.map(deliveries, &Admin.delivery_to_json/1)

          Responses.json(
            conn,
            200,
            Admin.page_to_json("deliveries", items, total, query.limit, query.offset)
          )

        {:error, error} ->
          Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc """
  `POST /api/v1/admin/deliveries/:id/retry`: requeues a `dead_letter`
  delivery and wakes the delivery worker. `409` for any other status.
  """
  def retry_delivery(conn, %{"id" => raw_id}) do
    conn = Responses.no_store(conn)

    with {:ok, admin} <- Auth.require_admin(conn),
         {:ok, id} <- Guards.uuid(conn, raw_id, "Delivery id") do
      case AdminDB.retry_delivery(admin, id) do
        {:ok, retried} ->
          DeliveryWorker.notify()

          Responses.json(
            conn,
            200,
            Jason.OrderedObject.new([{"delivery", Admin.delivery_to_json(retried)}])
          )

        {:error, :not_dead_letter} ->
          Responses.conflict(conn, "Only dead_letter deliveries can be retried")

        {:error, :not_found} ->
          Responses.not_found(conn, "Delivery not found")

        {:error, error} ->
          Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc """
  `GET /api/v1/admin/community-reports?status=&flagged_only=&limit=&offset=`,
  the most flagged first.
  """
  def community_reports(conn, _params) do
    conn = Responses.no_store(conn)

    with {:ok, _admin} <- Auth.require_admin(conn),
         {:ok, query} <-
           Guards.valid(conn, Admin.parse_community_reports_query(Guards.query_params(conn))) do
      case CommunityReports.admin_list(query) do
        {:ok, %{reports: reports, total: total}} ->
          items = Enum.map(reports, &CommunityReport.admin_to_json/1)

          Responses.json(
            conn,
            200,
            Admin.page_to_json("reports", items, total, query.limit, query.offset)
          )

        {:error, error} ->
          Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc """
  `POST /api/v1/admin/community-reports/:id/remove`: takes a Lost & Found
  report and its photos off the public site. `changed` is `false` when it
  was already removed (nothing changed, nothing audited).
  """
  def remove_community_report(conn, %{"id" => raw_id}) do
    conn = Responses.no_store(conn)

    with {:ok, admin} <- Auth.require_admin(conn),
         {:ok, id} <- Guards.uuid(conn, raw_id, "Report id") do
      case CommunityReports.admin_remove(admin, id) do
        {:ok, %{report: report, changed: changed}} ->
          if changed, do: Events.publish({:community_report_resolved, report.id, :removed})

          Responses.json(
            conn,
            200,
            Jason.OrderedObject.new([
              {"report", CommunityReport.admin_to_json(report)},
              {"changed", changed}
            ])
          )

        {:error, :not_found} ->
          Responses.not_found(conn, "Report not found")

        {:error, error} ->
          Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc "`GET /api/v1/admin/audit-logs?action=&limit=&offset=`, newest first."
  def audit_logs(conn, _params) do
    conn = Responses.no_store(conn)

    with {:ok, _admin} <- Auth.require_admin(conn),
         {:ok, query} <-
           Guards.valid(conn, Admin.parse_audit_query(Guards.query_params(conn))) do
      case AdminDB.list_audit_logs(query) do
        {:ok, %{audit_logs: entries, total: total}} ->
          items = Enum.map(entries, &Admin.audit_log_to_json/1)

          Responses.json(
            conn,
            200,
            Admin.page_to_json("audit_logs", items, total, query.limit, query.offset)
          )

        {:error, error} ->
          Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc "Router fallback: `405` with the path's `allow` header, `no-store`."
  def method_not_allowed(conn, _params) do
    conn
    |> Responses.no_store()
    |> Responses.method_not_allowed(conn.assigns.allow)
  end

  @doc "Router fallback for unknown `/api/v1/admin/*` paths: `404`, `no-store`."
  def not_found(conn, _params) do
    conn
    |> Responses.no_store()
    |> Responses.not_found("Not found")
  end
end
