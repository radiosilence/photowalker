# A static musl binary on scratch: webpki's roots are compiled in, so the image
# needs no certificate store.
#
# Compiled by CI's `auth-build` job rather than here. The context is a directory
# holding `<arch>/photowalker-auth` for each architecture:
#
#   docker buildx build -f crates/photowalker-auth/Dockerfile --platform linux/amd64 dist
FROM scratch

# --chmod because actions/upload-artifact does not preserve modes.
ARG TARGETARCH
COPY --chmod=755 ${TARGETARCH}/photowalker-auth /photowalker-auth

USER 65534:65534
EXPOSE 8080

ENTRYPOINT ["/photowalker-auth"]
