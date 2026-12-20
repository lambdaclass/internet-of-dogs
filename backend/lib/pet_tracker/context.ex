defmodule PetTracker.Context do
  @moduledoc """
  Request-independent settings resolved once at startup (the original Gleam
  backend's `web.Context`), stored in `:persistent_term` so handlers read
  them without copying.
  """

  alias PetTracker.Config
  alias PetTracker.Domain.Vapid

  @key {__MODULE__, :context}

  @enforce_keys [
    :static_dir,
    :secret_key_base,
    :demo_mode,
    :cookie_secure,
    :vapid,
    :vapid_public_key,
    :allow_insecure_delivery_urls,
    :delivery_max_attempts
  ]
  defstruct @enforce_keys

  @typedoc """
  `static_dir` is the absolute path of `priv/static`; `secret_key_base` keys
  the community map's location fuzzing; `vapid` is the VAPID key pair Web
  Push messages are signed with (resolved once at startup, so the key
  browsers subscribe with is the key the delivery worker signs with) and
  `vapid_public_key` its unpadded base64url public key, both `nil` when Web
  Push is disabled; `delivery_max_attempts` is given to every enqueued alert
  delivery.
  """
  @type t :: %__MODULE__{
          static_dir: String.t(),
          secret_key_base: String.t(),
          demo_mode: boolean(),
          cookie_secure: boolean(),
          vapid: Vapid.keypair() | nil,
          vapid_public_key: String.t() | nil,
          allow_insecure_delivery_urls: boolean(),
          delivery_max_attempts: pos_integer()
        }

  @spec new(Config.t(), String.t(), Vapid.keypair() | nil) :: t()
  def new(%Config{} = config, secret_key_base, vapid) do
    %__MODULE__{
      static_dir: Application.app_dir(:pet_tracker, "priv/static"),
      secret_key_base: secret_key_base,
      demo_mode: config.demo_mode,
      cookie_secure: config.cookie_secure,
      vapid: vapid,
      vapid_public_key: vapid && Vapid.public_key_base64url(vapid),
      allow_insecure_delivery_urls: config.allow_insecure_delivery_urls,
      delivery_max_attempts: config.delivery_max_attempts
    }
  end

  @spec put(t()) :: :ok
  def put(%__MODULE__{} = context), do: :persistent_term.put(@key, context)

  @spec get() :: t()
  def get, do: :persistent_term.get(@key)
end
