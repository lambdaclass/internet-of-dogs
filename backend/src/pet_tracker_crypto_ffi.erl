%% Thin wrappers around OTP's built-in `crypto` application for primitives
%% that gleam_crypto does not expose. No third-party NIFs are involved.
%%
%% P-256 keys use the encodings of the Web Push specifications: a public key
%% is the 65-byte uncompressed point `<<4, X:32/binary, Y:32/binary>>`
%% (RFC 8291 `p256dh`, RFC 8292 `k`), a private key the 32-byte big-endian
%% scalar, and an ES256 signature the 64-byte `R || S` of RFC 7515 rather
%% than the ASN.1 DER `SEQUENCE { r INTEGER, s INTEGER }` OpenSSL produces.
-module(pet_tracker_crypto_ffi).

-export([
    pbkdf2_sha256/4,
    generate_p256_keypair/0,
    p256_public_from_private/1,
    p256_public_key_valid/1,
    ecdsa_sign_p256_raw/2,
    ecdsa_verify_p256_raw/3,
    ecdh_p256/2,
    aes_128_gcm_encrypt/4,
    aes_128_gcm_decrypt/5
]).

%% Order of the P-256 base point: valid private scalars are 1..N-1.
-define(P256_N, 16#FFFFFFFF00000000FFFFFFFFFFFFFFFFBCE6FAADA7179E84F3B9CAC2FC632551).

%% PBKDF2-HMAC-SHA256 (RFC 8018), available since OTP 24.2.
pbkdf2_sha256(Password, Salt, Iterations, KeyLength) ->
    crypto:pbkdf2_hmac(sha256, Password, Salt, Iterations, KeyLength).

%% A fresh random P-256 key pair: `{Public65, Private32}`.
generate_p256_keypair() ->
    {Public, Private} = crypto:generate_key(ecdh, prime256v1),
    {Public, pad32(Private)}.

%% The uncompressed public point of a 32-byte private scalar.
p256_public_from_private(Private) ->
    case valid_private(Private) of
        false ->
            {error, nil};
        true ->
            try crypto:generate_key(ecdh, prime256v1, Private) of
                {<<4, _:64/binary>> = Public, _} -> {ok, Public};
                _ -> {error, nil}
            catch
                _:_ -> {error, nil}
            end
    end.

%% Whether a 65-byte uncompressed point lies on P-256. OpenSSL rejects points
%% off the curve when deriving a shared secret, so derive one with a
%% throwaway key.
p256_public_key_valid(<<4, _:64/binary>> = Public) ->
    {_, Private} = crypto:generate_key(ecdh, prime256v1),
    case ecdh_p256(Public, pad32(Private)) of
        {ok, _} -> true;
        {error, nil} -> false
    end;
p256_public_key_valid(_) ->
    false.

%% ES256 (ECDSA P-256 with SHA-256) over `Message`, as the 64-byte `R || S`.
ecdsa_sign_p256_raw(Message, Private) ->
    case valid_private(Private) of
        false ->
            {error, nil};
        true ->
            try crypto:sign(ecdsa, sha256, Message, [Private, prime256v1]) of
                Der -> der_to_raw(Der)
            catch
                _:_ -> {error, nil}
            end
    end.

%% Verify a 64-byte `R || S` ES256 signature with a 65-byte public point.
ecdsa_verify_p256_raw(Message, <<R:32/binary, S:32/binary>>, <<4, _:64/binary>> = Public) ->
    Der = raw_to_der(R, S),
    try
        crypto:verify(ecdsa, sha256, Message, Der, [Public, prime256v1])
    catch
        _:_ -> false
    end;
ecdsa_verify_p256_raw(_, _, _) ->
    false.

%% ECDH on P-256: the 32-byte X coordinate of `Private * PeerPublic`.
ecdh_p256(<<4, _:64/binary>> = PeerPublic, Private) ->
    case valid_private(Private) of
        false ->
            {error, nil};
        true ->
            try crypto:compute_key(ecdh, PeerPublic, Private, prime256v1) of
                Shared when is_binary(Shared), byte_size(Shared) =< 32 ->
                    {ok, pad32(Shared)};
                _ ->
                    {error, nil}
            catch
                _:_ -> {error, nil}
            end
    end;
ecdh_p256(_, _) ->
    {error, nil}.

%% AES-128-GCM with a 16-byte tag: `{Ciphertext, Tag}`.
aes_128_gcm_encrypt(Key, Iv, Plaintext, Aad) ->
    crypto:crypto_one_time_aead(aes_128_gcm, Key, Iv, Plaintext, Aad, 16, true).

%% The plaintext, or `{error, nil}` when the tag does not authenticate the
%% ciphertext (or the key, IV or tag has the wrong size).
aes_128_gcm_decrypt(Key, Iv, Ciphertext, Aad, Tag) ->
    try crypto:crypto_one_time_aead(aes_128_gcm, Key, Iv, Ciphertext, Aad, Tag, false) of
        Plaintext when is_binary(Plaintext) -> {ok, Plaintext};
        _ -> {error, nil}
    catch
        _:_ -> {error, nil}
    end.

%% Internals -------------------------------------------------------------------

valid_private(<<Scalar:256/big-unsigned>>) ->
    Scalar >= 1 andalso Scalar < ?P256_N;
valid_private(_) ->
    false.

pad32(Bytes) when byte_size(Bytes) >= 32 ->
    Bytes;
pad32(Bytes) ->
    Padding = (32 - byte_size(Bytes)) * 8,
    <<0:Padding, Bytes/binary>>.

%% DER `SEQUENCE { INTEGER r, INTEGER s }` -> `R || S`. A P-256 signature is
%% at most 72 bytes, so every length fits in one byte (short form).
der_to_raw(<<16#30, Length, Body:Length/binary>>) ->
    case Body of
        <<16#02, RLength, R:RLength/binary, 16#02, SLength, S:SLength/binary>> ->
            case {der_integer_to_32(R), der_integer_to_32(S)} of
                {{ok, R32}, {ok, S32}} -> {ok, <<R32/binary, S32/binary>>};
                _ -> {error, nil}
            end;
        _ ->
            {error, nil}
    end;
der_to_raw(_) ->
    {error, nil}.

%% A DER INTEGER is minimal two's complement: it gains a leading zero byte
%% when the high bit is set and drops leading zero bytes otherwise.
der_integer_to_32(Bytes) ->
    Stripped = strip_leading_zeros(Bytes),
    case byte_size(Stripped) =< 32 of
        true -> {ok, pad32(Stripped)};
        false -> {error, nil}
    end.

raw_to_der(R, S) ->
    RInt = der_integer(R),
    SInt = der_integer(S),
    Body = <<16#02, (byte_size(RInt)), RInt/binary, 16#02, (byte_size(SInt)), SInt/binary>>,
    <<16#30, (byte_size(Body)), Body/binary>>.

der_integer(Bytes) ->
    case strip_leading_zeros(Bytes) of
        <<>> -> <<0>>;
        <<High, _/binary>> = Stripped when High >= 16#80 -> <<0, Stripped/binary>>;
        Stripped -> Stripped
    end.

strip_leading_zeros(<<0, Rest/binary>>) -> strip_leading_zeros(Rest);
strip_leading_zeros(Bytes) -> Bytes.
