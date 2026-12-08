# Builds all three Rust programs (api, worker, mock-platform) into one small image.
# Each service picks its program with its start command, for example:
#   docker run unseen-backend unseen-api
#
# Stage 1 compiles; stage 2 keeps only the finished programs, so the final
# image is about 100 MB instead of several GB of compiler and build files.

FROM rust:1-bookworm AS build
WORKDIR /app

# Copy only the Cargo files first and build the dependencies with empty programs.
# Docker caches this step, so changing our own code doesn't recompile every library.
COPY Cargo.toml Cargo.lock ./
COPY api/Cargo.toml api/
COPY common/Cargo.toml common/
COPY worker/Cargo.toml worker/
COPY mock-platform/Cargo.toml mock-platform/
RUN for c in api common worker mock-platform; do \
      mkdir -p $c/src && echo 'fn main() {}' > $c/src/main.rs && touch $c/src/lib.rs; \
    done \
 && cargo build --release --locked --workspace \
 && rm -rf api/src common/src worker/src mock-platform/src

# Now the real code. `touch` makes Cargo notice the files changed.
COPY api api
COPY common common
COPY worker worker
COPY mock-platform mock-platform
RUN touch api/src/*.rs common/src/*.rs worker/src/*.rs mock-platform/src/*.rs \
 && cargo build --release --locked --workspace --bins

FROM debian:bookworm-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 unseen
COPY --from=build /app/target/release/unseen-api \
                  /app/target/release/unseen-worker \
                  /app/target/release/mock-platform /usr/local/bin/
USER unseen
ENV RUST_LOG=unseen_api=info,unseen_worker=info,mock_platform=info,tower_http=info
CMD ["unseen-api"]
