# Build stage for Go server
FROM golang:1.23-alpine AS server-builder
RUN apk add --no-cache gcc musl-dev
WORKDIR /build
COPY apps/server/go.mod apps/server/go.sum ./
RUN go mod download
COPY apps/server/ .
RUN CGO_ENABLED=1 go build -o obsync-server .

# Build stage for Rust client
FROM rust:1.82-alpine AS client-builder
WORKDIR /build
RUN apk add --no-cache musl-dev
COPY apps/client/Cargo.toml apps/client/Cargo.lock ./
RUN mkdir src && echo 'fn main() {}' > src/main.rs && cargo build --release && rm -rf src
COPY apps/client/src/ src/
RUN touch src/main.rs && cargo build --release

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
