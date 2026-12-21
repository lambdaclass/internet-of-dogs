defmodule InternetOfDogs.Domain.Owner do
  @moduledoc """
  Owner accounts: the people who sign in to the dashboard and own devices.
  Ported from the original Gleam backend.

  Emails are split and scanned with the same Erlang `string` functions as
  `gleam/string` (grapheme-aware `string:split/3` and
  `string:to_graphemes/1`), so the same addresses are accepted.
  """

  alias InternetOfDogs.Domain.{Decode, Time, Validation}

  @max_display_name_length 60
  @max_community_handle_length 40
  @profile_editable_fields ["community_handle"]
  @demo_email_suffix "@demo.local"
  @max_email_bytes 254
  @dev_session_fallback_name "Dev User"

  @typedoc """
  What an account may do: every account is an `:owner` of its own devices;
  an `:admin` is also a platform operator, allowed to call
  `/api/v1/admin/*`.
  """
  @type role :: :owner | :admin

  @typedoc """
  An owner account. `community_handle` is the optional public name shown next
  to the owner's pets on the community map; `nil` (the default) shows only
  the pet's name, and the account's `display_name` is never shown to other
  owners. `role` is `:owner` unless the account is a platform admin.
  """
  @type t :: %{
          id: String.t(),
          email: String.t(),
          display_name: String.t(),
          created_at: Time.t(),
          community_handle: String.t() | nil,
          role: role()
        }

  @typedoc """
  A seeded demo account, as listed by `GET /api/v1/auth/demo-accounts`.
  The dashboard signs in to it with `POST /api/v1/auth/demo-login`.
  """
  @type demo_account :: %{
          email: String.t(),
          display_name: String.t(),
          pet_count: non_neg_integer(),
          role: role()
        }

  @typedoc """
  An authenticated request: the owner and the digest of the session token it
  presented (needed to log that session out).
  """
  @type session :: %{owner: t(), token_hash: String.t()}

  @typedoc """
  The raw body of `POST /api/v1/auth/dev-session` (`DEV_AUTH_ENABLED`
  only), before validation. `display_name` is `nil` when absent or `null`.
  """
  @type dev_session_request :: %{email: String.t(), display_name: String.t() | nil}

  @typedoc """
  A validated development session request: the normalised email and the
  display name a new account gets (an existing account keeps its own).
  """
  @type dev_session :: %{email: String.t(), display_name: String.t()}

  @typedoc "The raw body of `POST /api/v1/auth/demo-login` (`DEMO_MODE` only)."
  @type demo_login_request :: %{email: String.t()}

  @typedoc """
  The raw body of `PATCH /api/v1/auth/me`. `fields` lists every key of the
  JSON object, so unknown keys can be rejected. `community_handle` is
  `:absent` when the key is missing and `nil` when it is `null` (which
  clears it).
  """
  @type profile_patch_request :: %{
          fields: [String.t()],
          community_handle: :absent | nil | String.t()
        }

  @typedoc "A validated profile update. `community_handle: nil` clears the handle."
  @type profile_patch :: %{community_handle: String.t() | nil}

  @spec max_display_name_length() :: pos_integer()
  def max_display_name_length, do: @max_display_name_length

  @spec max_community_handle_length() :: pos_integer()
  def max_community_handle_length, do: @max_community_handle_length

  @doc "The fields `PATCH /api/v1/auth/me` may change."
  @spec profile_editable_fields() :: [String.t()]
  def profile_editable_fields, do: @profile_editable_fields

  @doc """
  Accounts whose email ends with this suffix are the local demo accounts
  that `scripts/simulate_community.py` seeds. `GET
  /api/v1/auth/demo-accounts` lists them and `POST
  /api/v1/auth/demo-login` signs in to them, both only when `DEMO_MODE` is
  on.
  """
  @spec demo_email_suffix() :: String.t()
  def demo_email_suffix, do: @demo_email_suffix

  @doc """
  Whether a (normalised, see `normalize_email/1`) email is one of the local
  demo accounts: it ends with `demo_email_suffix/0`.
  """
  @spec demo_email?(String.t()) :: boolean()
  def demo_email?(email) when is_binary(email), do: String.ends_with?(email, @demo_email_suffix)

  # Roles ---------------------------------------------------------------------

  @doc "The value stored in `owners.role` and sent over the API."
  @spec role_to_string(role()) :: String.t()
  def role_to_string(:owner), do: "owner"
  def role_to_string(:admin), do: "admin"

  @spec role_from_string(term()) :: {:ok, role()} | {:error, String.t()}
  def role_from_string("owner"), do: {:ok, :owner}
  def role_from_string("admin"), do: {:ok, :admin}
  def role_from_string(_), do: {:error, "role must be one of: owner, admin"}

  @doc "Whether an owner (or a role) is a platform admin."
  @spec admin?(t() | role()) :: boolean()
  def admin?(%{role: role}), do: admin?(role)
  def admin?(:admin), do: true
  def admin?(_role), do: false

  # Demo login and development sessions ------------------------------------

  @doc """
  Decode the body of `POST /api/v1/auth/demo-login`: a JSON object with a
  string `email`. Other keys (a `password`, say) are ignored: demo logins
  never take one.
  """
  @spec decode_demo_login(term()) :: Decode.result(demo_login_request())
  def decode_demo_login(data) do
    with {:ok, email} <- Decode.field(data, "email", &Decode.string/1), do: {:ok, %{email: email}}
  end

  @doc """
  Decode the body of `POST /api/v1/auth/dev-session`: a JSON object with a
  string `email` and an optional (absent or `null`) string `display_name`.
  Other keys are ignored: a `role` in particular, so a caller can never
  choose its own role, and a `password`, which no account has.
  """
  @spec decode_dev_session(term()) :: Decode.result(dev_session_request())
  def decode_dev_session(data) do
    with {:ok, email} <- Decode.field(data, "email", &Decode.string/1),
         {:ok, display_name} <- Decode.nullable_field(data, "display_name", &Decode.string/1) do
      {:ok, %{email: email, display_name: display_name}}
    end
  end

  @doc """
  Validate a development session request: the email (normalised), then the
  display name when one is given. Without one, a new account is named after
  the email's local part (`dev_session_display_name/1`).
  """
  @spec validate_dev_session(dev_session_request()) ::
          {:ok, dev_session()} | {:error, String.t()}
  def validate_dev_session(request) do
    with {:ok, email} <- validate_email(request.email),
         {:ok, display_name} <- dev_session_name(request.display_name, email) do
      {:ok, %{email: email, display_name: display_name}}
    end
  end

  defp dev_session_name(nil, email), do: {:ok, dev_session_display_name(email)}
  defp dev_session_name(raw, _email), do: validate_display_name(raw)

  @doc """
  The display name of a development session account created without one:
  the local part of its (normalised, valid) email, trimmed and cut to
  `max_display_name_length/0` code points, or `"Dev User"` if nothing is
  left.
  """
  @spec dev_session_display_name(String.t()) :: String.t()
  def dev_session_display_name(email) do
    [local | _] = :string.split(email, "@", :leading)

    name =
      local
      |> String.to_charlist()
      |> Enum.take(@max_display_name_length)
      |> List.to_string()
      |> Validation.trim()

    if name == "", do: @dev_session_fallback_name, else: name
  end

  @doc "Emails are compared and stored trimmed and lowercased."
  @spec normalize_email(String.t()) :: String.t()
  def normalize_email(raw), do: raw |> Validation.trim() |> :string.lowercase()

  @doc """
  Normalise an email and check its basic shape: `local@domain.tld`, with a
  non-empty local part, a dot inside the domain, and no whitespace.
  """
  @spec validate_email(String.t()) :: {:ok, String.t()} | {:error, String.t()}
  def validate_email(raw) do
    email = normalize_email(raw)
    invalid = {:error, "email must be a valid email address"}

    if byte_size(email) <= @max_email_bytes and
         not Enum.any?(:string.to_graphemes(email), &whitespace?/1) do
      case :string.split(email, "@", :all) do
        [local, domain] -> if local != "" and domain?(domain), do: {:ok, email}, else: invalid
        _ -> invalid
      end
    else
      invalid
    end
  end

  defp domain?(domain) do
    labels = :string.split(domain, ".", :all)
    length(labels) >= 2 and Enum.all?(labels, &(&1 != ""))
  end

  # A grapheme that `string.trim` removes entirely.
  defp whitespace?(grapheme), do: Validation.trim(:unicode.characters_to_binary([grapheme])) == ""

  @doc """
  Trim a display name and require 1 to 60 characters. Length is counted in
  Unicode code points, like PostgreSQL's `char_length`.
  """
  @spec validate_display_name(String.t()) :: {:ok, String.t()} | {:error, String.t()}
  def validate_display_name(raw) do
    name = Validation.trim(raw)

    if code_points_between?(name, @max_display_name_length),
      do: {:ok, name},
      else: {:error, "display_name must be between 1 and 60 characters long"}
  end

  # Profile updates -----------------------------------------------------------

  @doc """
  Decode the body of `PATCH /api/v1/auth/me`: its keys first, then an
  optional, nullable `community_handle` string.
  """
  @spec decode_profile_patch(term()) :: Decode.result(profile_patch_request())
  def decode_profile_patch(data) do
    with {:ok, fields} <- Decode.object_keys(data),
         {:ok, community_handle} <-
           Decode.optional_field(
             data,
             "community_handle",
             :absent,
             Decode.optional(&Decode.string/1)
           ) do
      {:ok, %{fields: fields, community_handle: community_handle}}
    end
  end

  @doc "Reject unknown keys and empty patches, and trim and check the handle."
  @spec validate_profile_patch(profile_patch_request()) ::
          {:ok, profile_patch()} | {:error, String.t()}
  def validate_profile_patch(request) do
    with :ok <- Validation.check_patch_fields(request.fields, @profile_editable_fields, []) do
      case request.community_handle do
        raw when is_binary(raw) ->
          with {:ok, handle} <- validate_community_handle(raw),
               do: {:ok, %{community_handle: handle}}

        _null_or_absent ->
          {:ok, %{community_handle: nil}}
      end
    end
  end

  @doc """
  Trim a community handle and require 1 to 40 characters, counted in Unicode
  code points like PostgreSQL's `char_length`. Clearing the handle takes an
  explicit `null`, so a blank string is an error.
  """
  @spec validate_community_handle(String.t()) :: {:ok, String.t()} | {:error, String.t()}
  def validate_community_handle(raw) do
    handle = Validation.trim(raw)

    if code_points_between?(handle, @max_community_handle_length),
      do: {:ok, handle},
      else:
        {:error,
         "community_handle must be between 1 and 40 characters long (use null to clear it)"}
  end

  defp code_points_between?(string, max) do
    length = length(String.to_charlist(string))
    length >= 1 and length <= max
  end

  @doc """
  The public fields of an owner, sent only to the owner itself (and to
  platform admins). `role` tells the dashboard whether to offer the admin
  console. Never includes the password hash.
  """
  @spec to_json(t()) :: Jason.OrderedObject.t()
  def to_json(owner) do
    Jason.OrderedObject.new([
      {"id", owner.id},
      {"email", owner.email},
      {"display_name", owner.display_name},
      {"community_handle", owner.community_handle},
      {"role", role_to_string(owner.role)},
      {"created_at", Time.to_rfc3339(owner.created_at)}
    ])
  end

  @spec demo_account_to_json(demo_account()) :: Jason.OrderedObject.t()
  def demo_account_to_json(account) do
    Jason.OrderedObject.new([
      {"email", account.email},
      {"display_name", account.display_name},
      {"pet_count", account.pet_count},
      {"role", role_to_string(account.role)}
    ])
  end
end
