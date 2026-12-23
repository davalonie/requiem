# Sign-in with Authentik

The usual Compose signs users in with their Navidrome user and password. To add a **Entrar con Authentik**
button (OpenID Connect), enable the configuration below. The web app and the Android app both use it; Android
opens the sign-in page in an external browser.

## Provider and group

1. In the Authentik admin, create the group `requiem` in **Directory → Groups** and add the users who may enter.
2. In **Applications → Applications → Create with Provider**, create the Requiem application, slug `requiem`, with an
   OAuth2/OpenID provider. Choose a **confidential** client, the **Authorization Code** grant, a per-application
   issuer and an RSA signing key for **RS256**. Keep the client ID and store its secret on the server.
3. Select the **openid** and **profile** mappings and include the claims in the ID token. The profile mapping must
   emit `groups` as a list of names. For a new install, choose **User UUID** as the subject mode, and keep the
   chosen mode once users are linked.
4. Register the **strict** redirect URI `https://music.example/api/oidc/callback`. In the application, open
   **Policy / Group / User Bindings**, bind the group `requiem` and check the result with one user in the group and
   one without access. [Authentik OAuth2 provider](https://docs.goauthentik.io/add-secure-apps/providers/oauth2/)

## Server configuration

Store the client secret in `secrets/oidc-client-secret`, readable by the container's UID and with mode `0600`. In
the install's `.env`:

```dotenv
COMPOSE_FILE=compose.yaml:compose.authentik.yaml
MUSIC_PUBLIC_ORIGIN=https://music.example
MUSIC_COOKIE_SECURE=true
MUSIC_OIDC_ISSUER=https://identity.example/application/o/requiem/
MUSIC_OIDC_CLIENT_ID=requiem
MUSIC_OIDC_GROUP=requiem
```

Use the exact `issuer` value of the discovery document, including the trailing slash if it has one. The server
reads discovery and the public keys and exchanges the code over HTTPS, so the browser and Requiem must both reach
the same issuer. You can leave `MUSIC_OIDC_GROUP` out to let Authentik alone decide who may enter.

The [overlay](../compose.authentik.yaml) mounts the secret through `MUSIC_OIDC_SECRET_FILE` and reserves
`10.253.248.2/32` as Navidrome's trusted source on the private `library` network. If that subnet is taken, choose a
free one with `MUSIC_LIBRARY_SUBNET` and an address in it with `MUSIC_PROXY_IP`. The other containers of that network
take their addresses from `MUSIC_LIBRARY_IP_RANGE` (`10.253.248.8/29`), which must be inside the subnet and leave
`MUSIC_PROXY_IP` out. With an external Navidrome, set
`ExtAuth.UserHeader=X-Requiem-User` and limit `ExtAuth.TrustedSources` to the address Requiem connects from. The
entry proxy must keep the public Host header.
[Navidrome external authentication](https://www.navidrome.org/docs/usage/integration/authentication/)

## Linking an existing music account

The operator checks the Authentik identity and the music account in their own admin pages. With **User UUID**,
use the `uuid` field of the Authentik user as the subject. Copy the Navidrome user's native ID from its record (it
also appears as `userId` in `/api/me` when signed in with the local account). The command asks once for that
account's password, in a private prompt. Requiem must be stopped, because one program at a time may use its data:

```sh
docker compose stop music
docker compose run --rm music bind-oidc MUSIC_USER NAVIDROME_NATIVE_ID AUTHENTIK_USER_UUID
docker compose start music
```

Requiem checks the password and the ID against Navidrome and stores the unique association
`(issuer, subject) → user_id` in its own SQLite, with the derived Subsonic credential encrypted. Accounts created
by Requiem work the same way. Creating music users is still the administrator's job: an OIDC identity without an association is
refused.

On each Authentik sign-in, Requiem asks Navidrome `/api/user/{id}` with the private header and checks the current
ID, user name, libraries and role, and pings with the individual credential to make sure it still works. Music
requests keep using that individual Subsonic pair, also in background jobs. Navidrome invalidates the pair when
the music password changes; run the link command again to renew it.

## Return addresses

| Client | Return |
| --- | --- |
| Authentik to Requiem (all clients) | `https://music.example/api/oidc/callback` |
| Web, after the code is accepted | `https://music.example/?oidc=done` |
| Web, refused | `https://music.example/?oidc=denied`, or `failed` when it can be tried again |
| Android release / debug | `io.github.davalonie.requiem://oidc/callback` / `io.github.davalonie.requiem.debug://oidc/callback`, with a code or with the same word in `error` |

Only the HTTPS return to the server is registered in Authentik. The transaction lasts ten minutes and uses state,
nonce, PKCE S256 and a temporary HttpOnly SameSite=Lax cookie bound to the browser. The web session stays in an
HttpOnly SameSite=Strict cookie, and every operation keeps its origin and owner checks. Android receives a
one-time intermediate code valid for 90 seconds; only the app that created the verifier can redeem it on the chosen
server. The pending verifier and the session are encrypted with Android Keystore. If you build the app with a
custom `-PmusicApplicationId`, set the same base ID in `MUSIC_ANDROID_APPLICATION_ID` on the server.

Signing out of Requiem revokes the Requiem session. Authentik keeps its own browser session and may reuse it on the
next sign-in; to pick another identity, switch user or sign out in Authentik.

## When it does not let someone in

| What the person sees | Why |
| --- | --- |
| Authentik's own «Permission denied» page | The application has a binding that leaves them out |
| «That Authentik account may not use Requiem…» | They are not in `MUSIC_OIDC_GROUP`, their identity has no music account linked, or they cancelled |
| «Could not complete the Authentik sign-in» | It took over ten minutes, was finished in another browser, or Authentik did not answer. Try again |

Tried on 23-12-2026 with Authentik 2026.11.1, set up as above: web, and the way back to the Android app, with
someone in the group and someone out of it.
