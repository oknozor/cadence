# Playlist Bridge end-to-end test

Runs the bridge built from `Dockerfile.bridge` against a real Navidrome 0.65 and a real Lidarr in Docker.

## Run

```sh
deploy/e2e/run.sh
```

Needs Docker with Compose, `curl`, `jq`, `ffmpeg`, `openssl` and internet access (images, crates, the Lidarr metadata service and MusicBrainz).

Each run starts from nothing, uses only the Compose project `cadence-bridge-e2e`, publishes random ports on `127.0.0.1`, and removes its containers, volumes and `deploy/e2e/.work` at the end. Run one copy at a time. The Lidarr API key and the Navidrome passwords are generated for each run.

| Variable | Use |
|---|---|
| `E2E_KEEP=1` | Keep containers, volumes and `.work` for inspection. The next run removes them. |
| `E2E_SUBNET`, `E2E_GATEWAY` | Change the test network (default `172.31.231.0/24`, `172.31.231.1`) if it clashes with a network or VPN of the host. |

## What it checks

- Requests without identity, and identity headers from a peer outside `BRIDGE_TRUSTED_PROXIES`, are refused.
- A second user cannot read or change the first user's import.
- Matching by ISRC and by title and artist, one doubtful match that is accepted, album groups.
- Release search on MusicBrainz, song list, selection, skip, confirmation.
- In Lidarr: the artist is added unmonitored, only the requested album is monitored, the album search is sent.
- After the missing files are written and rescanned: Lidarr imports them, the bridge reports the album as completed, the Navidrome playlist is updated in source order, and a repeated sync changes nothing.

## What it does not prove

- Spotify login, playlist listing and import: the import is written directly into the data directory.
- Indexers, download clients, the Lidarr queue and its failure states: the download is simulated by writing silent files with MusicBrainz tags.
- Matching of real audio files: tags are ideal, and the audio is silence.
- An existing or unmonitored artist, approvals, resume, retry of a search, the "not found" state after a search.
- The authentik gateway, the Kubernetes manifests and the network policies: identity headers are sent by the script from the network gateway.
- That Navidrome refuses the identity header from outside the test network.
- The web interface.

Results depend on live MusicBrainz and Lidarr metadata, so a change or an outage there can fail the test.
