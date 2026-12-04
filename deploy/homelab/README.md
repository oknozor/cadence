# Cadence bridge on the homelab

## Vault keys to create

Path `media/cadence-bridge` in `hashicorp-vault`:

| Key | Value |
|---|---|
| `LIDARR_ROOT_FOLDER` | Lidarr root folder path for new albums |
| `LIDARR_QUALITY_PROFILE` | Name of the Lidarr quality profile |
| `LIDARR_METADATA_PROFILE` | Name of the Lidarr metadata profile |
| `MUSICBRAINZ_CONTACT` | Email or URL sent to MusicBrainz in the User-Agent |

Only to use hoohoot's own Spotify app instead of Lidarr's: `SPOTIFY_LOGIN` (`own`), `SPOTIFY_CLIENT_ID`, `SPOTIFY_CLIENT_SECRET`.

`LIDARR_API_KEY` is not created here: it is read from `downloads/lidarr`, field `LIDARR__AUTH__APIKEY`.

## Install

1. Build and push the image: `docker build -f Dockerfile.bridge -t ghcr.io/sergejomon/cadence-bridge:0.1.0 .` then `docker push ghcr.io/sergejomon/cadence-bridge:0.1.0`.
2. Copy `homelab/cadence-bridge` to `kubernetes/apps/media/cadence-bridge` in the homelab repository.
3. Add `./cadence-bridge/ks.yaml` to `kubernetes/apps/media/kustomization.yaml`.
4. Before the first deployment, check from a pod in the cluster that a Subsonic `ping` and `getPlaylists` on Navidrome succeed with only `x-authentik-username`.

## Network and sign-in

- The pod uses the existing `egress.home.arpa/navidrome`, `egress.home.arpa/lidarr` and `egress.home.arpa/internet` policies. No new network policy is needed.
- Only the external gateway may reach the pod (`ingress.home.arpa/gateway-external`). `BRIDGE_TRUSTED_PROXIES` is the pod network, so keep that restriction.
- `app/httproute.yaml` refuses any request in which the client sends one of the listed `x-authentik-*` headers. The gateway answers it with an error and the bridge never receives it.
- Do not set `recomputeRoute` on the SecurityPolicy and do not use the `security-policy/forward-auth` component: the route would be chosen again after sign-in and every signed-in request would be refused.
- Do not replace the guard with a `RequestHeaderModifier` that removes these headers: it runs after sign-in and would remove the real ones.

## Backup

All data is in the `/data` volume, backed up by the `kopiur` component.
