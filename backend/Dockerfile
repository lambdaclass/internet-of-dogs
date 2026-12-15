# syntax=docker/dockerfile:1

# Build context: the repository root, so the `test` stage can read the shared
# protocol vectors in `protocol/vectors/`. Build with
#   docker build -f backend/Dockerfile .                 (runtime image)
#   docker build -f backend/Dockerfile --target test .   (format, build, tests)
# `backend/Dockerfile.dockerignore` allowlists the files the build needs, so
# `firmware/`, `.git/` and build outputs never reach the Docker daemon.

# Build stage -----------------------------------------------------------------
# The Gleam image ships Erlang/OTP 28.4.1 on Alpine 3.23. The runtime stage
# below uses the exact same OTP release so the compiled BEAM files load cleanly.
FROM ghcr.io/gleam-lang/gleam:v1.15.2-erlang-alpine AS builder

# The project sits at /repo/backend so that `../protocol/vectors` resolves
# like it does in a checkout.
WORKDIR /repo/backend

COPY backend/gleam.toml backend/manifest.toml ./
RUN gleam deps download

COPY backend/src ./src
COPY backend/test ./test
# priv/static holds the live map and priv/migrations the SQL migrations applied
# at startup. Both must be present before the export so they are bundled into
# the shipment, where wisp.priv_directory("pet_tracker") finds them.
COPY backend/priv ./priv
RUN gleam build --warnings-as-errors \
 && gleam export erlang-shipment

# Test stage (opt-in): docker build -f backend/Dockerfile --target test .
# The protocol vectors are only needed here, so the runtime image does not
# depend on them.
FROM builder AS test
COPY protocol/vectors /repo/protocol/vectors
RUN gleam format --check src test \
 && gleam test

# Runtime stage (default) ------------------------------------------------------
FROM erlang:28.4.1-alpine AS runtime

RUN addgroup -S app && adduser -S -G app -H -h /app app

COPY --from=builder --chown=app:app /repo/backend/build/erlang-shipment /app

USER app
WORKDIR /app

ENV PORT=8080
EXPOSE 8080

ENTRYPOINT ["/app/entrypoint.sh"]
CMD ["run"]
