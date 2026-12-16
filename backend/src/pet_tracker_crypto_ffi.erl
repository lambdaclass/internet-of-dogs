%% Thin wrappers around OTP's built-in `crypto` application for primitives
%% that gleam_crypto does not expose. No third-party NIFs are involved.
-module(pet_tracker_crypto_ffi).

-export([pbkdf2_sha256/4]).

%% PBKDF2-HMAC-SHA256 (RFC 8018), available since OTP 24.2.
pbkdf2_sha256(Password, Salt, Iterations, KeyLength) ->
    crypto:pbkdf2_hmac(sha256, Password, Salt, Iterations, KeyLength).
