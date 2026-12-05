#!/usr/bin/env bash
set -euo pipefail

HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
WORK="$HERE/.work"

export E2E_WORK="$WORK"
export E2E_SUBNET="${E2E_SUBNET:-172.31.231.0/24}"
export E2E_GATEWAY="${E2E_GATEWAY:-172.31.231.1}"
E2E_UID=$(id -u)
E2E_GID=$(id -g)
E2E_LIDARR_API_KEY=$(openssl rand -hex 16)
NAVIDROME_PASSWORD=$(openssl rand -hex 16)
export E2E_UID E2E_GID E2E_LIDARR_API_KEY

ALICE=e2e-alice
BOB=e2e-bob
ADMIN=e2e-admin
PLAYLIST_NAME="E2E Bridge Mix"
IMPORT_ID=spotify-e2eplaylist
DUMMY_GROUP=e2e-album-dummy
SKIPPED_GROUP=e2e-album-ram
PORTISHEAD=8f6bd1e4-fbe1-4f50-aa9b-94c450ec0f11

compose() {
    docker compose -p cadence-bridge-e2e --env-file /dev/null -f "$HERE/compose.yaml" "$@"
}

step() {
    printf '\n== %s\n' "$*"
}

fail() {
    printf 'FAIL: %s\n' "$*" >&2
    exit 1
}

cleanup() {
    local status=$?
    trap - EXIT
    if [ "$status" -ne 0 ]; then
        printf '\n== Last service logs\n' >&2
        compose logs --no-color --tail 40 >&2 || true
    fi
    if [ "${E2E_KEEP:-0}" = 1 ]; then
        printf '\nContainers and volumes of project cadence-bridge-e2e are kept. The next run removes them.\n'
    else
        compose down --volumes --remove-orphans >/dev/null 2>&1 || printf 'WARNING: cleanup failed\n' >&2
        rm -rf "$WORK"
    fi
    if [ "$status" -eq 0 ]; then
        printf '\nPASS\n'
    else
        printf '\nFAILED\n' >&2
    fi
    exit "$status"
}

check() {
    local what=$1 json=$2 filter=$3
    shift 3
    if ! jq -e "$@" "$filter" >/dev/null <<<"$json"; then
        printf '%s\n' "$json" | head -c 4000 >&2
        printf '\n' >&2
        fail "$what"
    fi
    printf 'ok   %s\n' "$what"
}

http() {
    local expected=$1 answer status
    shift
    answer=$(curl -sS --max-time 600 -w '\n%{http_code}' "$@") || fail "no answer: ${*: -1}"
    status=${answer##*$'\n'}
    answer=${answer%$'\n'*}
    if [ "$status" != "$expected" ]; then
        printf '%s\n' "$answer" | head -c 4000 >&2
        printf '\n' >&2
        fail "expected $expected, got $status: ${*: -1}"
    fi
    printf '%s' "$answer"
}

bridge() {
    local user=$1 expected=$2 method=$3 path=$4
    local args=(-X "$method" -H "x-authentik-uid: uid-$user" -H "x-authentik-username: $user")
    if [ $# -ge 5 ]; then
        args+=(-H 'content-type: application/json' --data "$5")
    fi
    http "$expected" "${args[@]}" "$BRIDGE_URL/api/bridge$path"
}

lidarr() {
    local expected=$1 method=$2 path=$3
    local args=(-X "$method" -H "x-api-key: $E2E_LIDARR_API_KEY")
    if [ $# -ge 4 ]; then
        args+=(-H 'content-type: application/json' --data "$4")
    fi
    http "$expected" "${args[@]}" "$LIDARR_URL/api/v1$path"
}

subsonic() {
    local user=$1 method=$2 answer
    shift 2
    local args=(-G -H "x-authentik-username: $user" --data-urlencode "u=$user" -d v=1.16.1 -d c=e2e -d f=json)
    local pair
    for pair in "$@"; do
        args+=(--data-urlencode "$pair")
    done
    answer=$(http 200 "${args[@]}" "$NAVIDROME_URL/rest/$method")
    jq -e '."subsonic-response".status == "ok"' >/dev/null <<<"$answer" || fail "Navidrome $method: $answer"
    jq '."subsonic-response"' <<<"$answer"
}

wait_until() {
    local what=$1 seconds=$2
    shift 2
    local deadline=$((SECONDS + seconds))
    until "$@" >/dev/null 2>&1; do
        if [ "$SECONDS" -ge "$deadline" ]; then
            fail "timed out after ${seconds}s waiting for $what"
        fi
        read -rt 2 <>"$WORK/pause" || true
    done
    printf 'ok   %s\n' "$what"
}

published() {
    local address
    address=$(compose port "$1" "$2")
    printf 'http://%s' "$address"
}

make_track() {
    local file=$1 seconds=$2
    shift 2
    local args=() tag
    for tag in "$@"; do
        args+=(-metadata "$tag")
    done
    mkdir -p "$(dirname "$file")"
    ffmpeg -nostdin -loglevel error -y -f lavfi -i anullsrc=r=8000:cl=mono -t "$seconds" \
        "${args[@]}" -c:a flac -sample_fmt s16 "$file"
}

library_track() {
    local artist=$1 album=$2 number=$3 title=$4 seconds=$5
    shift 5
    make_track "$WORK/music/library/$artist/$album/$number - $title.flac" "$seconds" \
        "artist=$artist" "album_artist=$artist" "album=$album" "title=$title" "track=$number" "$@"
}

navidrome_scanned() {
    subsonic "$ADMIN" getScanStatus | jq -e '.scanStatus.scanning == false'
}

navidrome_has() {
    subsonic "$ALICE" search3 "query=$1" songCount=20 |
        jq -e --arg title "$1" '[.searchResult3.song[]? | select(.title == $title)] | length > 0'
}

song_id() {
    local answer
    answer=$(subsonic "$ALICE" search3 "query=$1" songCount=20)
    jq -er --arg title "$1" '[.searchResult3.song[]? | select(.title == $title)][0].id' <<<"$answer"
}

playlist_songs() {
    local answer
    answer=$(subsonic "$ALICE" getPlaylist "id=$1")
    jq -c '[.playlist.entry[]?.id]' <<<"$answer"
}

source_track() {
    jq -nc --arg id "$1" --arg name "$2" --arg artist "$3" --arg album "$4" --arg albumId "$5" \
        --argjson durationMs "$6" --arg isrc "${7:-}" \
        '{id: $id, name: $name, artists: [$artist], album: $album, albumId: $albumId,
          durationMs: $durationMs, isrc: (if $isrc == "" then null else $isrc end)}'
}

seed_import() {
    local dir="$WORK/bridge/users/uid-$ALICE/imports"
    mkdir -p "$dir"
    {
        source_track t0 "Bohemian Rhapsody" "Queen" "A Night at the Opera" e2e-album-opera 354947 GBUM71029604
        source_track t1 "Don’t Stop Me Now" "Queen" "Jazz" e2e-album-jazz 209413
        source_track t2 "Glory Box" "Portishead" "Dummy" "$DUMMY_GROUP" 306000
        source_track t3 "Roads" "Portishead" "Dummy" "$DUMMY_GROUP" 305000
        source_track t4 "Come as You Are" "Nirvana" "Nevermind" e2e-album-nevermind 218920
        source_track t5 "Get Lucky" "Daft Punk" "Random Access Memories" "$SKIPPED_GROUP" 369626
    } | jq -s --arg id "$IMPORT_ID" --arg name "$PLAYLIST_NAME" '{
        id: $id, source: "spotify", sourcePlaylistId: "e2eplaylist", name: $name,
        snapshotAt: "2026-01-01T00:00:00.000Z", tracks: .,
        matches: [to_entries[] | {position: .key, track: .value, library: null, closest: null,
            confidence: "none", method: null, doubtful: false, decision: null}],
        groups: [], requests: [], link: null, skippedCount: 0, awaitingGroupIds: [], revision: 1
    }' >"$dir/$IMPORT_ID.json"
}

for tool in docker curl jq ffmpeg openssl; do
    command -v "$tool" >/dev/null || fail "$tool is not installed"
done

trap cleanup EXIT

step "Start from nothing"
compose down --volumes --remove-orphans >/dev/null 2>&1
rm -rf "$WORK"
mkdir -p "$WORK/music/library" "$WORK/music/lidarr" "$WORK/bridge"
mkfifo "$WORK/pause"

step "Create the starting library"
library_track "Queen" "A Night at the Opera" 11 "Bohemian Rhapsody" 354.9 "ISRC=GBUM71029604"
library_track "Queen" "Jazz" 12 "Don't Stop Me Now" 209.4
library_track "Nirvana" "Nevermind" 03 "Come as You Are" 2
seed_import

step "Build and start the services"
compose build bridge
compose up -d --no-build
NAVIDROME_URL=$(published navidrome 4533)
LIDARR_URL=$(published lidarr 8686)
BRIDGE_URL=$(published bridge 8080)
wait_until "Navidrome answers" 120 curl -sf "$NAVIDROME_URL/ping"
wait_until "Lidarr answers" 180 curl -sf -H "x-api-key: $E2E_LIDARR_API_KEY" "$LIDARR_URL/api/v1/system/status"
wait_until "the bridge answers" 60 curl -sf "$BRIDGE_URL/api/bridge/health"

step "Configure Navidrome"
http 200 -H 'content-type: application/json' \
    --data "{\"username\":\"$ADMIN\",\"password\":\"$NAVIDROME_PASSWORD\"}" \
    "$NAVIDROME_URL/auth/createAdmin" >/dev/null
login=$(http 200 -H 'content-type: application/json' \
    --data "{\"username\":\"$ADMIN\",\"password\":\"$NAVIDROME_PASSWORD\"}" \
    "$NAVIDROME_URL/auth/login")
token=$(jq -er .token <<<"$login")
for user in "$ALICE" "$BOB"; do
    http 200 -H "x-nd-authorization: Bearer $token" -H 'content-type: application/json' \
        --data "{\"userName\":\"$user\",\"name\":\"$user\",\"password\":\"$(openssl rand -hex 16)\",\"isAdmin\":false}" \
        "$NAVIDROME_URL/api/user" >/dev/null
done
subsonic "$ADMIN" startScan fullScan=true >/dev/null
wait_until "Navidrome finished scanning" 120 navidrome_scanned
wait_until "Navidrome lists the library" 60 navidrome_has "Bohemian Rhapsody"
rhapsody=$(song_id "Bohemian Rhapsody")
stop_me=$(song_id "Don't Stop Me Now")
come=$(song_id "Come as You Are")
http 200 -G --data-urlencode "u=$ALICE" -d v=1.16.1 -d c=e2e -d f=json "$NAVIDROME_URL/rest/ping" |
    jq -e '."subsonic-response".status == "failed"' >/dev/null || fail "Navidrome accepted a request without identity"
printf 'ok   Navidrome refuses a request without the identity header\n'

step "Configure Lidarr"
quality=$(lidarr 200 GET /qualityprofile | jq -er '.[] | select(.name == "Lossless") | .id')
metadata=$(lidarr 200 GET /metadataprofile | jq -er '.[] | select(.name == "Standard") | .id')
lidarr 201 POST /rootfolder "$(jq -nc --argjson q "$quality" --argjson m "$metadata" \
    '{name: "music", path: "/music", defaultQualityProfileId: $q, defaultMetadataProfileId: $m,
      defaultMonitorOption: "none", defaultNewItemMonitorOption: "none", defaultTags: []}')" >/dev/null
check "Lidarr can reach the root folder" "$(lidarr 200 GET /rootfolder)" \
    'length == 1 and .[0].path == "/music" and .[0].accessible'

step "Identity and isolation"
http 401 "$BRIDGE_URL/api/bridge/imports" >/dev/null
http 401 "$BRIDGE_URL/api/bridge/imports/$IMPORT_ID" >/dev/null
http 401 -X POST -H 'content-type: application/json' --data '{"expectedRevision":1}' \
    "$BRIDGE_URL/api/bridge/imports/$IMPORT_ID/rematch" >/dev/null
printf 'ok   requests without identity are refused\n'
outside=$(compose exec -T lidarr curl -s -o /dev/null -w '%{http_code}' \
    -H "x-authentik-uid: uid-$ALICE" -H "x-authentik-username: $ALICE" http://bridge:8080/api/bridge/imports)
[ "$outside" = 401 ] || fail "identity headers from an untrusted peer got $outside"
printf 'ok   identity headers from an untrusted peer are refused\n'
check "the owner sees the import" "$(bridge "$ALICE" 200 GET /imports)" \
    'length == 1 and .[0].id == $id and .[0].matchedCount == 0' --arg id "$IMPORT_ID"
check "a second user sees no import" "$(bridge "$BOB" 200 GET /imports)" 'length == 0'
bridge "$BOB" 404 GET "/imports/$IMPORT_ID" >/dev/null
bridge "$BOB" 404 GET "/imports/$IMPORT_ID/requests" >/dev/null
bridge "$BOB" 404 POST "/imports/$IMPORT_ID/rematch" '{"expectedRevision":1}' >/dev/null
bridge "$BOB" 404 POST "/imports/$IMPORT_ID/sync-preview" >/dev/null
printf 'ok   a second user cannot read or change the first import\n'

step "Match against Navidrome"
answer=$(bridge "$ALICE" 200 POST "/imports/$IMPORT_ID/rematch" '{"expectedRevision":1}')
check "two songs are matched for sure and one is doubtful" "$answer" '
    .added == 2
    and (.import.matches | map(.library.id) == [$a, $b, null, null, $c, null])
    and (.import.matches[0] | .confidence == "exact" and .method == "isrc")
    and (.import.matches[1] | .confidence == "high" and .doubtful == false)
    and (.import.matches[4] | .confidence == "low" and .doubtful)' \
    --arg a "$rhapsody" --arg b "$stop_me" --arg c "$come"
check "missing songs are grouped by album" "$answer" \
    '[.import.groups[].id] == [$dummy, $ram] and (.import.groups[0].tracks | length) == 2' \
    --arg dummy "$DUMMY_GROUP" --arg ram "$SKIPPED_GROUP"
revision=$(jq -er .import.revision <<<"$answer")
answer=$(bridge "$ALICE" 200 POST "/imports/$IMPORT_ID/decisions" \
    "{\"position\":4,\"decision\":\"accepted\",\"expectedRevision\":$revision}")
check "the doubtful match is accepted" "$answer" '.matches[4].decision == "accepted"'
revision=$(jq -er .revision <<<"$answer")

step "Search for a release and select it"
answer=$(bridge "$ALICE" 200 POST "/imports/$IMPORT_ID/groups/$DUMMY_GROUP/search" \
    "{\"mode\":\"auto\",\"expectedRevision\":$revision}")
revision=$(jq -er .revision <<<"$answer")
release=$(jq -er --arg group "$DUMMY_GROUP" --arg artist "$PORTISHEAD" '
    [.groups[] | select(.id == $group) | .candidates[]
        | select(.name == "Dummy" and .artistMbId == $artist and .primaryType == "Album"
            and .secondaryTypes == [])][0].musicbrainzId' <<<"$answer") ||
    fail "the studio album Dummy was not found"
printf 'ok   the search offers the studio album\n'
answer=$(bridge "$ALICE" 200 POST "/imports/$IMPORT_ID/groups/$DUMMY_GROUP/select" \
    "{\"musicbrainzId\":\"$release\",\"expectedRevision\":$revision}")
check "the release is selected" "$answer" '.groups[0].selected == $release' --arg release "$release"
answer=$(bridge "$ALICE" 200 GET "/imports/$IMPORT_ID/groups/$DUMMY_GROUP/releases/$release/tracks")
check "the song list of the release holds both missing songs" "$answer" \
    '[.songs[] | select(.state == "found" or .state == "probable") | .trackId] | contains(["t2", "t3"])'
revision=$(jq -er .revision <<<"$answer")
answer=$(bridge "$ALICE" 200 POST "/imports/$IMPORT_ID/groups/$SKIPPED_GROUP/skip" \
    "{\"skipped\":true,\"expectedRevision\":$revision}")
check "the other missing album is skipped" "$answer" '.groups[1].skipped'

step "Confirm the request"
summary=$(bridge "$ALICE" 200 POST "/imports/$IMPORT_ID/confirm-summary")
check "the plan adds one artist and one album" "$summary" '
    (.albums | length) == 1 and .albums[0].action == "addArtistAndSearch"
    and (.artistsToAdd | length) == 1 and .artistsToAdd[0].artistMbId == $artist
    and .artistsToAdd[0].rootFolder.path == "/music"
    and .artistsToAdd[0].qualityProfile.name == "Lossless"
    and .artistsToAdd[0].metadataProfile.name == "Standard"
    and .skippedGroupCount == 1' --arg artist "$PORTISHEAD"
bridge "$BOB" 404 POST "/imports/$IMPORT_ID/confirm" "{\"planId\":$(jq .planId <<<"$summary")}" >/dev/null
bridge "$ALICE" 409 POST "/imports/$IMPORT_ID/confirm" '{"planId":"outdated"}' >/dev/null
check "nothing is added before a valid confirmation" "$(lidarr 200 GET /artist)" 'length == 0'
answer=$(bridge "$ALICE" 202 POST "/imports/$IMPORT_ID/confirm" "{\"planId\":$(jq .planId <<<"$summary")}")
check "the confirmation is accepted" "$answer" '.running and (.requests | length) == 1'

request_run_ended() {
    bridge "$ALICE" 200 GET "/imports/$IMPORT_ID/requests" | jq -e '.running == false'
}
wait_until "the request run ended" 660 request_run_ended
answer=$(bridge "$ALICE" 200 GET "/imports/$IMPORT_ID/requests")
check "the artist was added and the search sent" "$answer" '
    .runError == null and (.requests[0] | .step == "done" and .status == "searching"
        and .artistAdded and .lidarrArtistId > 0 and .lidarrAlbumId > 0 and .searchCommandId > 0
        and .message == null and .readError == null)'
artist_id=$(jq -er '.requests[0].lidarrArtistId' <<<"$answer")
album_id=$(jq -er '.requests[0].lidarrAlbumId' <<<"$answer")
command_id=$(jq -er '.requests[0].searchCommandId' <<<"$answer")

step "Check Lidarr"
artists=$(lidarr 200 GET /artist)
check "Lidarr holds the artist, unmonitored" "$artists" '
    length == 1 and (.[0] | .id == $id and .foreignArtistId == $artist and .monitored == false
        and .monitorNewItems == "none" and .qualityProfileId == $q and .metadataProfileId == $m
        and (.path | startswith("/music/")))' \
    --argjson id "$artist_id" --arg artist "$PORTISHEAD" --argjson q "$quality" --argjson m "$metadata"
artist_path=$(jq -er '.[0].path' <<<"$artists")
check "only the requested album is monitored" "$(lidarr 200 GET "/album?artistId=$artist_id")" \
    '[.[] | select(.monitored) | .foreignAlbumId] == [$release]' --arg release "$release"
check "Lidarr received the album search" "$(lidarr 200 GET "/command/$command_id")" \
    '.name == "AlbumSearch" and .body.albumIds == [$id]' --argjson id "$album_id"

step "Sync the playlist before the download"
preview=$(bridge "$ALICE" 200 POST "/imports/$IMPORT_ID/sync-preview")
check "the preview creates a playlist with the three library songs" "$preview" \
    '.mode == "create" and .add == [$a, $b, $c] and .missing == [2, 3, 5] and .blocked == null' \
    --arg a "$rhapsody" --arg b "$stop_me" --arg c "$come"
answer=$(bridge "$ALICE" 200 POST "/imports/$IMPORT_ID/sync" "{\"previewId\":$(jq .previewId <<<"$preview")}")
check "the playlist is created" "$answer" '.status == "synced" and .matchedTracks == 3 and .warnings == []'
playlist=$(jq -er .playlistId <<<"$answer")
[ "$(playlist_songs "$playlist")" = "$(jq -nc --args '$ARGS.positional' "$rhapsody" "$stop_me" "$come")" ] ||
    fail "Navidrome holds other songs than the first sync sent"
check "Navidrome shows the playlist to its owner" "$(subsonic "$ALICE" getPlaylist "id=$playlist")" \
    '.playlist.name == $name and .playlist.owner == $user' --arg name "$PLAYLIST_NAME" --arg user "$ALICE"
check "Navidrome does not list it for the second user" "$(subsonic "$BOB" getPlaylists)" \
    '[.playlists.playlist[]?] | length == 0'

step "Simulate the download"
album=$(lidarr 200 GET "/album/$album_id")
edition=$(jq -er '[.releases[] | select(.monitored)][0].foreignReleaseId' <<<"$album")
year=$(jq -er '.releaseDate[0:4]' <<<"$album")
tracks=$(lidarr 200 GET "/track?artistId=$artist_id&albumId=$album_id")
total=$(jq -er 'length' <<<"$tracks")
[ "$total" -gt 0 ] || fail "Lidarr lists no tracks for the album"
folder="$WORK/music/lidarr/${artist_path#/music/}/Dummy ($year)"
while IFS=$'\t' read -r number disc milliseconds recording release_track title; do
    seconds=$(jq -n --argjson ms "$milliseconds" '$ms / 1000')
    make_track "$folder/$(printf '%02d' "$number") - ${title//\//-}.flac" "$seconds" \
        "artist=Portishead" "album_artist=Portishead" "album=Dummy" "title=$title" \
        "track=$number" "tracktotal=$total" "disc=$disc" "date=$year" \
        "MUSICBRAINZ_ARTISTID=$PORTISHEAD" "MUSICBRAINZ_ALBUMARTISTID=$PORTISHEAD" \
        "MUSICBRAINZ_RELEASEGROUPID=$release" "MUSICBRAINZ_ALBUMID=$edition" \
        "MUSICBRAINZ_TRACKID=$recording" "MUSICBRAINZ_RELEASETRACKID=$release_track"
done < <(jq -r '.[] | [.absoluteTrackNumber, .mediumNumber, .duration, .foreignRecordingId,
    .foreignTrackId, .title] | @tsv' <<<"$tracks")
printf 'ok   wrote %s files for the requested album\n' "$total"
lidarr 201 POST /command "$(jq -nc --arg path "$artist_path" --argjson id "$artist_id" \
    '{name: "RescanFolders", folders: [$path], filter: "matched", addNewArtists: false, artistIds: [$id]}')" >/dev/null

lidarr_has_all_files() {
    lidarr 200 GET "/album/$album_id" |
        jq -e '.statistics.totalTrackCount > 0 and .statistics.trackFileCount >= .statistics.totalTrackCount'
}
wait_until "Lidarr imported every file" 240 lidarr_has_all_files
answer=$(bridge "$ALICE" 200 GET "/imports/$IMPORT_ID/requests")
check "the bridge reports the album as completed" "$answer" '
    .requests[0] | .status == "completed" and .trackFileCount == $total and .totalTrackCount == $total
        and .readError == null' --argjson total "$total"

subsonic "$ADMIN" startScan fullScan=true >/dev/null
wait_until "Navidrome finished rescanning" 120 navidrome_scanned
wait_until "Navidrome lists the downloaded songs" 60 navidrome_has "Glory Box"
wait_until "Navidrome lists the whole download" 60 navidrome_has "Roads"
glory=$(song_id "Glory Box")
roads=$(song_id "Roads")

step "Sync the playlist after the download"
preview=$(bridge "$ALICE" 200 POST "/imports/$IMPORT_ID/sync-preview")
check "the preview adds the downloaded songs" "$preview" '
    .mode == "update" and .add == [$g, $r] and .remove == [] and .keep == [$a, $b, $c]
    and .missing == [5] and .blocked == null' \
    --arg a "$rhapsody" --arg b "$stop_me" --arg c "$come" --arg g "$glory" --arg r "$roads"
answer=$(bridge "$ALICE" 200 POST "/imports/$IMPORT_ID/sync" "{\"previewId\":$(jq .previewId <<<"$preview")}")
check "the same playlist is updated" "$answer" \
    '.status == "synced" and .playlistId == $id and .matchedTracks == 5 and .warnings == []' --arg id "$playlist"
wanted=$(jq -nc --args '$ARGS.positional' "$rhapsody" "$stop_me" "$glory" "$roads" "$come")
[ "$(playlist_songs "$playlist")" = "$wanted" ] || fail "Navidrome does not hold the songs in source order"
printf 'ok   Navidrome holds the five songs in source order\n'
preview=$(bridge "$ALICE" 200 POST "/imports/$IMPORT_ID/sync-preview")
answer=$(bridge "$ALICE" 200 POST "/imports/$IMPORT_ID/sync" "{\"previewId\":$(jq .previewId <<<"$preview")}")
check "a repeated sync changes nothing" "$answer" '.status == "unchanged" and .playlistId == $id' --arg id "$playlist"
check "Navidrome holds one playlist" "$(subsonic "$ALICE" getPlaylists)" '.playlists.playlist | length == 1'
check "the import is up to date" "$(bridge "$ALICE" 200 GET /imports)" \
    '.[0] | .matchedCount == 5 and .completedCount == 1 and .attentionCount == 0 and .synced'
bridge "$BOB" 404 GET "/imports/$IMPORT_ID" >/dev/null
logs=$(compose logs --no-color bridge)
if grep -qF "$E2E_LIDARR_API_KEY" <<<"$logs"; then
    fail "the bridge logged the Lidarr API key"
fi
printf 'ok   the bridge log does not hold the Lidarr API key\n'
