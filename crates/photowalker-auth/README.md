# photowalker-auth

Holds the secret of photowalker's Strava app, at [photowalker.blit.cc](https://photowalker.blit.cc). Strava wants the secret for every sign-in and renewal, and a program people download cannot keep one.

| Request | Answer |
| --- | --- |
| `GET /client` | `{"client_id": "…"}`, for the page the user signs in on |
| `POST /token` | Strava's answer to `grant_type=authorization_code` with a `code`, or `grant_type=refresh_token` with a `refresh_token` |
| `POST /revoke` | Gives up the access that `token` belongs to |

Bodies are forms. The sign-in page sends the browser back to photowalker on the user's own computer, and activities are read from Strava directly, so what passes through here is a code or a token on its way to Strava and the tokens on their way back. None of it is stored or logged.

The connection to Strava prefers the post-quantum key exchange X25519MLKEM768 ([RFC 10024](https://www.rfc-editor.org/rfc/rfc10024)), since the secret and the refresh tokens outlive it: a recording of it should not give them up to a later quantum computer. If Strava stopped accepting that, the connection would fall back to elliptic curves alone.

Strava's own refusals keep their status. This service answers 502 when Strava cannot be reached or refuses the app itself, which means the ID or secret is wrong, and 503 when too many requests are waiting on Strava. It limits nobody by address: whatever stands in front of it does.

## Running it

`STRAVA_CLIENT_ID` and `STRAVA_CLIENT_SECRET` come from [strava.com/settings/api](https://www.strava.com/settings/api), and `PORT` is 8080 unless set. The app's Authorization Callback Domain is `127.0.0.1`, so that Strava sends codes only to the computer the user is sitting at.

It ships as the image `ghcr.io/radiosilence/photowalker-auth` and the Pulumi package `@radiosilence/photowalker-auth-pulumi`, in `deploy/pulumi`, which deploys that image:

```ts
const { routes } = createPhotowalkerAuth(provider, "default", "photowalker.example.com", {
  clientId: "12345",
  clientSecret: pulumi.secret(secret),
  nodeSelector: {},
});
```

It makes no Ingress: route the hostname to the Service, `photowalker-auth-service`.

## Releasing

The image and the package share a version of their own, in `Cargo.toml`, `deploy/pulumi/package.json` and `APP_VERSION` in `deploy/pulumi/src/versions.ts`; a test compares them. A push to main that changes it releases both, tagged `photowalker-auth-v<version>`, once the checks have passed, without waiting for the plug-in's Mac build.
