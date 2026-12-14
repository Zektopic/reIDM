# reIDM's service on a server or NAS, without a window: downloads into /downloads, its list and
# settings in /data, and remote control on port 61080 for phones and computers on the local
# network. Build from the repository's root:
#
#   docker build -f packaging/docker/Dockerfile -t reidm .
#   docker run -d --name reidm -p 61080:61080 -v reidm-data:/data -v ~/Downloads:/downloads \
#     -e REIDM_REMOTE_PASSWORD='a long password' reidm
#
# Then open http://<the server's address>:61080/ on a phone. See docs/SERVER.md.

FROM rust:1-bookworm AS build
# `--build-arg CARGO_BUILD_JOBS=2` keeps the build to two cores on a machine doing other work.
ARG CARGO_BUILD_JOBS
ENV CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS}
WORKDIR /src
COPY . .
# The service only: the window and its desktop libraries are no use here.
RUN cargo build --release --locked -p reidm

FROM debian:bookworm-slim
# Certificates for HTTPS and FTPS; ffmpeg joins YouTube's picture and sound.
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates ffmpeg \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --uid 1000 --create-home reidm \
 && mkdir -p /data /downloads \
 && chown reidm:reidm /data /downloads
COPY --from=build /src/target/release/reidm /usr/local/bin/reidm
ENV REIDM_DATA_DIR=/data \
    REIDM_REMOTE=on \
    REIDM_REMOTE_PORT=61080
VOLUME ["/data", "/downloads"]
EXPOSE 61080
USER reidm
ENTRYPOINT ["reidm", "daemon", "--dir", "/downloads"]
