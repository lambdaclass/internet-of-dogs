defmodule InternetOfDogs.Domain.MobilePushToken do
  @moduledoc """
  Native mobile push tokens (iOS and Android), delivered through the Expo
  Push API (`InternetOfDogs.DeliveryWorker` posts every alert to
  `EXPO_PUSH_URL`, which forwards it to APNs or FCM).

  The mobile app gets its token from `expo-notifications`
  (`getExpoPushTokenAsync`) and registers it with
  `POST /api/v1/push/mobile-tokens`:

      {"platform": "ios",
       "token": "ExponentPushToken[xxxxxxxxxxxxxxxxxxxxxx]",
       "provider": "expo",
       "device_label": "Ana's iPhone"}

  `provider` is optional and defaults to `expo`, the only provider so far;
  `device_label` is an optional, owner-facing name for the install.
  Registering the same token again updates its platform, provider and label
  and keeps its id. A token belongs to one owner at a time: registering it
  under another account moves it there.
  """

  alias InternetOfDogs.Domain.{Decode, Time, Uuid, Validation}

  @max_token_length 512
  @max_device_label_length 120
  @expo_token_prefixes ["ExponentPushToken[", "ExpoPushToken["]

  # Whitespace and invisible characters: separators (Z*), controls and
  # format characters such as zero-width spaces (C*), and `\s`.
  @forbidden_token_chars ~r/[\s\p{Z}\p{C}]/u

  @type platform :: :ios | :android
  @type provider :: :expo

  @typedoc "A stored token."
  @type t :: %{
          id: Uuid.t(),
          owner_id: Uuid.t(),
          platform: platform(),
          provider: provider(),
          token: String.t(),
          device_label: String.t() | nil,
          created_at: Time.t(),
          updated_at: Time.t()
        }

  @typedoc "A validated token, ready to store."
  @type new_token :: %{
          platform: platform(),
          provider: provider(),
          token: String.t(),
          device_label: String.t() | nil
        }

  @typedoc "A decoded `POST /api/v1/push/mobile-tokens` body, not yet validated."
  @type request :: %{
          platform: String.t(),
          provider: String.t(),
          token: String.t(),
          device_label: String.t() | nil
        }

  def max_token_length, do: @max_token_length
  def max_device_label_length, do: @max_device_label_length

  @spec platform_to_string(platform()) :: String.t()
  def platform_to_string(:ios), do: "ios"
  def platform_to_string(:android), do: "android"

  @spec platform_from_string(String.t()) :: {:ok, platform()} | :error
  def platform_from_string("ios"), do: {:ok, :ios}
  def platform_from_string("android"), do: {:ok, :android}
  def platform_from_string(_), do: :error

  @spec provider_to_string(provider()) :: String.t()
  def provider_to_string(:expo), do: "expo"

  @spec provider_from_string(String.t()) :: {:ok, provider()} | :error
  def provider_from_string("expo"), do: {:ok, :expo}
  def provider_from_string(_), do: :error

  # Requests ---------------------------------------------------------------------

  @doc """
  Decode `platform` and `token` (required strings), `provider` (a string,
  `expo` when absent or `null`) and `device_label` (a string, absent or
  `null`). Any other field is ignored.
  """
  @spec decode_request(term()) :: Decode.result(request())
  def decode_request(json) do
    with {:ok, platform} <- Decode.field(json, "platform", &Decode.string/1),
         {:ok, token} <- Decode.field(json, "token", &Decode.string/1),
         {:ok, provider} <- Decode.nullable_field(json, "provider", &Decode.string/1),
         {:ok, device_label} <- Decode.nullable_field(json, "device_label", &Decode.string/1) do
      {:ok,
       %{
         platform: platform,
         provider: provider || "expo",
         token: token,
         device_label: device_label
       }}
    end
  end

  @spec validate(request()) :: {:ok, new_token()} | {:error, String.t()}
  def validate(request) do
    with {:ok, platform} <- validate_platform(request.platform),
         {:ok, provider} <- validate_provider(request.provider),
         {:ok, token} <- validate_token(request.token, provider),
         {:ok, device_label} <- validate_device_label(request.device_label) do
      {:ok, %{platform: platform, provider: provider, token: token, device_label: device_label}}
    end
  end

  defp validate_platform(raw) do
    case platform_from_string(raw) do
      {:ok, platform} -> {:ok, platform}
      :error -> {:error, "platform must be one of: ios, android"}
    end
  end

  defp validate_provider(raw) do
    case provider_from_string(raw) do
      {:ok, provider} -> {:ok, provider}
      :error -> {:error, "provider must be one of: expo"}
    end
  end

  @doc """
  A push token of `provider`, trimmed: at most 512 characters, with no
  whitespace or control characters inside. An Expo token is
  `ExponentPushToken[...]` or `ExpoPushToken[...]` with something between
  the brackets. The delivery worker checks stored tokens again before
  sending.
  """
  @spec validate_token(String.t(), provider()) :: {:ok, String.t()} | {:error, String.t()}
  def validate_token(raw, provider) do
    token = Validation.trim(raw)

    cond do
      token == "" ->
        {:error, "token must not be empty"}

      :string.length(token) > @max_token_length ->
        {:error, "token must be at most #{@max_token_length} characters"}

      Regex.match?(@forbidden_token_chars, token) ->
        {:error, "token must not contain whitespace or control characters"}

      not provider_token?(provider, token) ->
        {:error, "token must be an Expo push token: ExponentPushToken[...] or ExpoPushToken[...]"}

      true ->
        {:ok, token}
    end
  end

  # A known prefix, a closing `]`, and at least one byte between them.
  defp provider_token?(:expo, token) do
    Enum.any?(@expo_token_prefixes, fn prefix ->
      String.starts_with?(token, prefix) and String.ends_with?(token, "]") and
        byte_size(token) > byte_size(prefix) + 1
    end)
  end

  defp validate_device_label(nil), do: {:ok, nil}

  defp validate_device_label(raw) do
    case Validation.trim(raw) do
      "" ->
        {:ok, nil}

      label ->
        if :string.length(label) <= @max_device_label_length,
          do: {:ok, label},
          else: {:error, "device_label must be at most #{@max_device_label_length} characters"}
    end
  end

  # JSON -------------------------------------------------------------------------

  @doc "A token as the API returns it (no owner)."
  @spec to_json(t()) :: Jason.OrderedObject.t()
  def to_json(token) do
    Jason.OrderedObject.new([
      {"id", token.id},
      {"platform", platform_to_string(token.platform)},
      {"provider", provider_to_string(token.provider)},
      {"token", token.token},
      {"device_label", token.device_label},
      {"created_at", Time.to_rfc3339(token.created_at)},
      {"updated_at", Time.to_rfc3339(token.updated_at)}
    ])
  end
end
