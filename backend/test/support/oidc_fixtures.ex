defmodule InternetOfDogs.OidcFixtures do
  @moduledoc """
  Test helpers for Sign in with Google and Apple: RSA key pairs published
  as JWKs, RS256 id_tokens signed with them, and P-256 PEM keys like
  Apple's `.p8` files. Everything uses OTP's `:public_key`, like the code
  under test, but builds tokens independently of it.
  """

  @doc "A fresh RSA-2048 private key (`{:RSAPrivateKey, ...}`)."
  def rsa_private_key, do: :public_key.generate_key({:rsa, 2048, 65_537})

  @doc "The public JWK of an RSA private key, with `kid`."
  def jwk(private_key, kid, extra \\ %{}) do
    modulus = elem(private_key, 2)
    exponent = elem(private_key, 3)

    Map.merge(
      %{
        "kty" => "RSA",
        "kid" => kid,
        "use" => "sig",
        "alg" => "RS256",
        "n" => b64(:binary.encode_unsigned(modulus)),
        "e" => b64(:binary.encode_unsigned(exponent))
      },
      extra
    )
  end

  @doc "A compact RS256 JWT of `claims`, header `alg`/`kid` (plus `header` overrides)."
  def sign_rs256(claims, private_key, kid, header \\ %{}) do
    header = Map.merge(%{"alg" => "RS256", "kid" => kid, "typ" => "JWT"}, header)
    signing_input = b64(Jason.encode!(header)) <> "." <> b64(Jason.encode!(claims))
    signing_input <> "." <> b64(:public_key.sign(signing_input, :sha256, private_key))
  end

  @doc "Claims of a valid id_token for `audience`/`nonce`, issued `now`."
  def claims(issuer, audience, nonce, now, extra \\ %{}) do
    Map.merge(
      %{
        "iss" => issuer,
        "aud" => audience,
        "sub" => "110169484474386276334",
        "email" => "Ana@Example.com ",
        "email_verified" => true,
        "nonce" => nonce,
        "iat" => now,
        "exp" => now + 3600
      },
      extra
    )
  end

  @doc """
  A P-256 private key as PKCS#8 PEM (`-----BEGIN PRIVATE KEY-----`, like
  Apple's `.p8` files) and as SEC1 PEM, with its 32-byte scalar and 65-byte
  public point.
  """
  def p256_pem do
    {public, scalar} = InternetOfDogs.Domain.P256.generate_keypair()
    curve = {:namedCurve, {1, 2, 840, 10045, 3, 1, 7}}
    ec_key = {:ECPrivateKey, :ecPrivkeyVer1, scalar, curve, public, :asn1_NOVALUE}

    pkcs8 = :public_key.pem_encode([:public_key.pem_entry_encode(:PrivateKeyInfo, ec_key)])
    sec1 = :public_key.pem_encode([:public_key.pem_entry_encode(:ECPrivateKey, ec_key)])
    %{pkcs8: pkcs8, sec1: sec1, scalar: scalar, public: public}
  end

  @doc "Unpadded base64url."
  def b64(bytes), do: Base.url_encode64(bytes, padding: false)
end
