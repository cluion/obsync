# Release tag (e.g. v0.1.0) injected by the release workflow so the image
# reports the same version as the standalone binaries. Empty for local builds,
# which then fall back to the in-source defaults.
ARG VERSION

# Build stage for Go server
FROM golang:1.26-alpine AS server-builder
ARG VERSION
RUN apk add --no-cache gcc musl-dev
WORKDIR /build
COPY apps/server/go.mod apps/server/go.sum ./
RUN go mod download
COPY apps/server/ .
RUN V="${VERSION#v}"; CGO_ENABLED=1 go build -ldflags "-X main.serverVersion=${V:-0.1.0-dev}" -o obsync-server .

# Build stage for Rust client
FROM rust:1.96-alpine AS client-builder
ARG VERSION
WORKDIR /build
RUN apk add --no-cache musl-dev
# build.rs must be present for both the dependency-cache build and the real
# build: it sets OBSYNC_PKG_VERSION, which version.rs reads via env!().
COPY apps/client/Cargo.toml apps/client/Cargo.lock apps/client/build.rs ./
RUN mkdir src && echo 'fn main() {}' > src/main.rs && cargo build --release && rm -rf src
COPY apps/client/src/ src/
# OBSYNC_VERSION lets build.rs bake in the tag; empty falls back to Cargo.toml.
RUN touch src/main.rs && OBSYNC_VERSION="${VERSION#v}" cargo build --release

# Runtime stage
FROM alpine:3.20
RUN apk add --no-cache ca-certificates
COPY --from=server-builder /build/obsync-server /usr/bin/obsync-server
COPY --from=client-builder /build/target/release/obsync /usr/bin/obsync
EXPOSE 8080
VOLUME /data
ENV OBSYNC_DATA_DIR=/data
ENV OBSYNC_LISTEN=0.0.0.0:8080
# Keep the SQLite metadata DB inside the /data volume so it survives container
# recreation (otherwise it would land outside the volume and be lost).
ENV OBSYNC_DB_PATH=/data/obsync.db
ENTRYPOINT ["obsync-server"]
