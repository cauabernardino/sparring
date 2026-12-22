# The sparring CLI on a base with no shell and no libc. It compiles nothing:
# the build context is a folder with the Linux release archives (build.yml).

FROM scratch AS amd64
ADD sparring-x86_64-unknown-linux-musl.tar.gz /

FROM scratch AS arm64
ADD sparring-aarch64-unknown-linux-musl.tar.gz /

FROM ${TARGETARCH} AS archive

FROM gcr.io/distroless/static-debian13
COPY --from=archive /sparring /usr/local/bin/
COPY --from=archive /LICENSE /NOTICE /LICENSE-QUICKFIX /usr/share/doc/sparring/
# A published port does not reach 127.0.0.1 in the container.
ENV SPARRING_HOST=0.0.0.0
WORKDIR /work
ENTRYPOINT ["/usr/local/bin/sparring"]
