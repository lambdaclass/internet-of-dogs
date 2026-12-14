# syntax=docker/dockerfile:1

# Build stage -----------------------------------------------------------------
# The Gleam image ships Erlang/OTP 28.4.1 on Alpine 3.23. The runtime stage
# below uses the exact same OTP release so the compiled BEAM files load cleanly.
FROM ghcr.io/gleam-lang/gleam:v1.15.2-erlang-alpine AS builder

WORKDIR /build

COPY gleam.toml manifest.toml ./
RUN gleam deps download

COPY src ./src
COPY test ./test
# priv/static holds the live map and priv/migrations the SQL migrations applied
# at startup. Both must be present before the export so they are bundled into
# the shipment, where wisp.priv_directory("pet_tracker") finds them.
COPY priv ./priv
RUN gleam build --warnings-as-errors \
 && gleam export erlang-shipment

# Test stage (opt-in): docker build --target test .
FROM builder AS test
RUN gleam format --check src test \
 && gleam test

# Runtime stage (default) ------------------------------------------------------
FROM erlang:28.4.1-alpine AS runtime

RUN addgroup -S app && adduser -S -G app -H -h /app app

COPY --from=builder --chown=app:app /build/build/erlang-shipment /app

USER app
WORKDIR /app

ENV PORT=8080
EXPOSE 8080

ENTRYPOINT ["/app/entrypoint.sh"]
CMD ["run"]
