defmodule InternetOfDogs.Domain.Webhook do
  @moduledoc """
  Owner webhooks: HTTPS endpoints that receive every alert as a signed JSON
  POST. Ported from the original Gleam backend.

  Each webhook has its own secret (`whsec_` + 64 hex digits), returned only
  when the webhook is created and when it is rotated. Every delivery carries

      X-Internet-Of-Dogs-Timestamp: <unix seconds>
      X-Internet-Of-Dogs-Signature: sha256=<hex HMAC-SHA256(secret, timestamp + "." + body)>
      X-Internet-Of-Dogs-Delivery-Id: <alert id>     (also sent as Idempotency-Key)

  The HMAC key is the whole secret string, prefix included. Receivers
  recompute the signature over the raw body, compare in constant time,
  reject stale timestamps, and use the delivery id to process each alert
  once: deliveries are retried, so the same alert may arrive more than once.

  String length, slicing, lowercasing and searching use the same Erlang
  `string` functions as the Gleam standard library (grapheme clusters), so
  every URL is accepted or rejected with the same message.
  """

  alias InternetOfDogs.Domain.{Alert, Decode, Time, Url, Uuid, Validation}

  @signature_header "x-internet-of-dogs-signature"
  @timestamp_header "x-internet-of-dogs-timestamp"
  @delivery_id_header "x-internet-of-dogs-delivery-id"
  @event_header "x-internet-of-dogs-event"
  @secret_prefix "whsec_"
  @max_name_length 100
  @max_url_length 2048
  # Random bytes per secret: 256 bits.
  @secret_bytes 32
  @editable_fields ["active", "name", "url"]

  @typedoc "A stored webhook. `secret` is never part of `to_json/1`."
  @type t :: %{
          id: Uuid.t(),
          owner_id: Uuid.t(),
          name: String.t(),
          url: String.t(),
          secret: String.t(),
          active: boolean(),
          created_at: Time.t()
        }

  @typedoc "A validated `POST /api/v1/webhooks` body."
  @type new_webhook :: %{name: String.t(), url: String.t(), active: boolean()}

  @typedoc "A validated `PATCH /api/v1/webhooks/:id` body; `nil` keeps a field."
  @type patch :: %{name: String.t() | nil, url: String.t() | nil, active: boolean() | nil}

  @type request :: %{name: String.t(), url: String.t(), active: boolean() | nil}

  @type patch_request :: %{
          fields: [String.t()],
          name: String.t() | nil,
          url: String.t() | nil,
          active: boolean() | nil
        }

  # Header names are lowercase, as `httpc` sends them.
  def signature_header, do: @signature_header
  def timestamp_header, do: @timestamp_header
  def delivery_id_header, do: @delivery_id_header
  def event_header, do: @event_header
  def secret_prefix, do: @secret_prefix
  def max_name_length, do: @max_name_length
  def max_url_length, do: @max_url_length

  # Requests ---------------------------------------------------------------------

  @spec decode_request(term()) :: Decode.result(request())
  def decode_request(json) do
    with {:ok, name} <- Decode.field(json, "name", &Decode.string/1),
         {:ok, url} <- Decode.field(json, "url", &Decode.string/1),
         {:ok, active} <- Decode.present_field(json, "active", &Decode.bool/1) do
      {:ok, %{name: name, url: url, active: active}}
    end
  end

  @spec validate(request(), boolean()) :: {:ok, new_webhook()} | {:error, String.t()}
  def validate(request, allow_insecure) do
    with {:ok, name} <- validate_name(request.name),
         {:ok, url} <- validate_url(request.url, allow_insecure) do
      active = if request.active == nil, do: true, else: request.active
      {:ok, %{name: name, url: url, active: active}}
    end
  end

  @spec decode_patch(term()) :: Decode.result(patch_request())
  def decode_patch(json) do
    with {:ok, fields} <- Decode.object_keys(json),
         {:ok, name} <- Decode.present_field(json, "name", &Decode.string/1),
         {:ok, url} <- Decode.present_field(json, "url", &Decode.string/1),
         {:ok, active} <- Decode.present_field(json, "active", &Decode.bool/1) do
      {:ok, %{fields: fields, name: name, url: url, active: active}}
    end
  end

  @doc """
  Only `name`, `url` and `active` can change; the secret changes through
  `POST /api/v1/webhooks/:id/rotate-secret`.
  """
  @spec validate_patch(patch_request(), boolean()) :: {:ok, patch()} | {:error, String.t()}
  def validate_patch(request, allow_insecure) do
    with :ok <- Validation.check_patch_fields(request.fields, @editable_fields, []),
         {:ok, name} <- optional(request.name, &validate_name/1),
         {:ok, url} <- optional(request.url, &validate_url(&1, allow_insecure)) do
      {:ok, %{name: name, url: url, active: request.active}}
    end
  end

  defp optional(nil, _check), do: {:ok, nil}
  defp optional(value, check), do: check.(value)

  defp validate_name(raw) do
    with {:ok, name} <- Validation.non_empty(raw, "name") do
      if :string.length(name) <= @max_name_length,
        do: {:ok, name},
        else: {:error, "name must be at most #{@max_name_length} characters"}
    end
  end

  # URLs -------------------------------------------------------------------------

  @doc "Validate a webhook `url`. See `validate_url_field/3`."
  @spec validate_url(String.t(), boolean()) :: {:ok, String.t()} | {:error, String.t()}
  def validate_url(raw, allow_insecure), do: validate_url_field(raw, "url", allow_insecure)

  @doc """
  Validate an outgoing delivery URL (a webhook `url` or a push `endpoint`)
  named `field` in error messages.

  The URL must be absolute, at most 2048 characters, with an `https` scheme
  (or `http` when `allow_insecure` is set, for local development and test
  receivers), a host, and no credentials, fragment, whitespace or control
  characters. Delivery requests never follow redirects, so the validated URL
  is the only place a request can go.
  """
  @spec validate_url_field(String.t(), String.t(), boolean()) ::
          {:ok, String.t()} | {:error, String.t()}
  def validate_url_field(raw, field, allow_insecure) do
    schemes = if allow_insecure, do: "http:// or https://", else: "https://"

    scheme_allowed =
      case raw |> slice(0, 8) |> :string.lowercase() do
        "https://" -> true
        "http://" <> _ -> allow_insecure
        _ -> false
      end

    cond do
      raw == "" ->
        {:error, field <> " must not be empty"}

      forbidden_char?(raw) ->
        {:error, field <> " must not contain whitespace or control characters"}

      not scheme_allowed ->
        {:error, field <> " must start with " <> schemes}

      :string.length(raw) > @max_url_length ->
        {:error, field <> " must be at most #{@max_url_length} characters"}

      true ->
        case Url.parse(raw) do
          :error -> {:error, field <> " must be a valid URL"}
          {:ok, parsed} -> check_parsed_url(raw, parsed, field)
        end
    end
  end

  defp forbidden_char?(raw) do
    raw
    |> String.to_charlist()
    |> Enum.any?(fn code -> code <= 0x20 or code == 0x7F or (code >= 0x80 and code <= 0x9F) end)
  end

  defp check_parsed_url(raw, parsed, field) do
    cond do
      parsed.host in [nil, ""] ->
        {:error, field <> " must include a host"}

      parsed.userinfo != nil ->
        {:error, field <> " must not include credentials"}

      parsed.fragment != nil ->
        {:error, field <> " must not include a fragment"}

      parsed.port != nil and (parsed.port < 1 or parsed.port > 65_535) ->
        {:error, field <> " has an invalid port"}

      # `uri_string` reads `https://user@host` as credentials, but also
      # tolerates `@` it cannot place; refuse any `@` before the path.
      contains?(authority_of(raw), "@") ->
        {:error, field <> " must not include credentials"}

      true ->
        {:ok, raw}
    end
  end

  # The part of a URL between `//` and the next `/`, `?` or `#` grapheme.
  defp authority_of(url) do
    case :string.split(url, "//") do
      [_, rest] ->
        rest |> graphemes() |> Enum.take_while(&(&1 not in ["/", "?", "#"])) |> Enum.join()

      _ ->
        ""
    end
  end

  # Secrets and signatures --------------------------------------------------------

  @doc "A new random secret: `whsec_` followed by 64 lowercase hex digits."
  @spec generate_secret() :: String.t()
  def generate_secret, do: @secret_prefix <> to_hex(:crypto.strong_rand_bytes(@secret_bytes))

  @doc """
  The `X-Internet-Of-Dogs-Signature` value for a body sent at `timestamp_s`:
  `sha256=` and the lowercase hex HMAC-SHA256, keyed with the secret, of
  `"<timestamp_s>.<body>"`.
  """
  @spec sign(String.t(), integer(), String.t()) :: String.t()
  def sign(secret, timestamp_s, body),
    do: "sha256=" <> to_hex(signature_bytes(secret, timestamp_s, body))

  @doc "Check a signature header in constant time."
  @spec verify(String.t(), integer(), String.t(), String.t()) :: boolean()
  def verify(secret, timestamp_s, body, header) do
    with "sha256=" <> hex <- Validation.trim(header),
         {:ok, provided} <- decode_hex(hex) do
      expected = signature_bytes(secret, timestamp_s, body)
      byte_size(expected) == byte_size(provided) and :crypto.hash_equals(expected, provided)
    else
      _ -> false
    end
  end

  defp signature_bytes(secret, timestamp_s, body),
    do: :crypto.mac(:hmac, :sha256, secret, Integer.to_string(timestamp_s) <> "." <> body)

  # `bit_array.base16_decode`: `binary:decode_hex/1`, either case.
  defp decode_hex(hex) do
    {:ok, :binary.decode_hex(hex)}
  rescue
    ArgumentError -> :error
  end

  # Deliveries -----------------------------------------------------------------------

  @doc """
  The JSON body delivered for an alert, to webhooks and (encrypted) to Web
  Push subscriptions. `delivery_id` is the alert id, the idempotency key that
  stays the same across retries and channels.
  """
  @spec payload(Alert.t()) :: String.t()
  def payload(alert) do
    Jason.encode!(
      Jason.OrderedObject.new([
        {"event", "alert"},
        {"delivery_id", alert.id},
        {"alert", Alert.to_json(alert)}
      ])
    )
  end

  @doc "The headers of a signed delivery of `body` (see the module docs)."
  @spec request_headers(String.t(), Uuid.t(), integer(), String.t()) :: [{String.t(), String.t()}]
  def request_headers(secret, alert_id, timestamp_s, body) do
    [
      {"user-agent", "internet-of-dogs-webhooks/1.0"},
      {@event_header, "alert"},
      {@delivery_id_header, alert_id},
      {"idempotency-key", alert_id},
      {@timestamp_header, Integer.to_string(timestamp_s)},
      {@signature_header, sign(secret, timestamp_s, body)}
    ]
  end

  # JSON -------------------------------------------------------------------------

  @doc "A webhook as the API returns it. Never includes the secret."
  @spec to_json(t()) :: Jason.OrderedObject.t()
  def to_json(webhook), do: Jason.OrderedObject.new(fields(webhook))

  @doc """
  A webhook with its secret: only in the responses that create the webhook or
  rotate its secret.
  """
  @spec created_to_json(t()) :: Jason.OrderedObject.t()
  def created_to_json(webhook),
    do: Jason.OrderedObject.new(fields(webhook) ++ [{"secret", webhook.secret}])

  defp fields(webhook) do
    [
      {"id", webhook.id},
      {"name", webhook.name},
      {"url", webhook.url},
      {"active", webhook.active},
      {"created_at", Time.to_rfc3339(webhook.created_at)}
    ]
  end

  # Erlang string helpers, as gleam_stdlib calls them ------------------------------

  defp to_hex(bytes), do: Base.encode16(bytes, case: :lower)

  # `string.slice`: grapheme clusters, via `string:slice/3`.
  defp slice(string, start, length) do
    case :string.slice(string, start, length) do
      binary when is_binary(binary) -> binary
      chardata -> :unicode.characters_to_binary(chardata)
    end
  end

  # `string.contains`: `string:find/2`.
  defp contains?(string, pattern), do: :string.find(string, pattern) != :nomatch

  # `string.to_graphemes`: `string:next_grapheme/1` until the string is empty.
  defp graphemes(string) do
    case :string.next_grapheme(string) do
      [grapheme | rest] ->
        [
          :unicode.characters_to_binary([grapheme])
          | graphemes(:unicode.characters_to_binary(rest))
        ]

      _ ->
        []
    end
  end
end
