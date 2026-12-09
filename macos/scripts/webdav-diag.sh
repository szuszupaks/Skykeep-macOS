#!/bin/bash
# WebDAV-diagnosztika: lépésenként lefuttatja, amit a Skykeep „Kapcsolat tesztelése” csinál,
# és kiírja a szerver válaszkódját. Csak a saját próbafájljait hozza létre és törli.
# A jelszót a Terminál kéri be, sehova nem menti.
#
# Használat:  macos/scripts/webdav-diag.sh <mappa-cím> <felhasználó> [helyi-ip]
# Példa:      macos/scripts/webdav-diag.sh https://nas.example.com:5006/Share/Skykeep myuser 192.168.1.10
set -u
URL="${1%/}"; USER_NAME="$2"; LOCAL="${3:-}"
HOSTPORT=$(echo "$URL" | sed -E 's#^https://([^/]+).*#\1#')
HOST="${HOSTPORT%%:*}"; PORT="${HOSTPORT##*:}"; [ "$PORT" = "$HOST" ] && PORT=443
RESOLVE=(); [ -n "$LOCAL" ] && RESOLVE=(--resolve "$HOST:$PORT:$LOCAL")
read -r -s -p "Jelszó ($USER_NAME): " PASS; echo
step() {  # step <leírás> <curl-argumentumok...>
  local what="$1"; shift
  local code
  code=$(curl -s -o /dev/null -w "%{http_code}" --max-time 20 "${RESOLVE[@]}" -u "$USER_NAME:$PASS" "$@")
  printf "%-46s %s\n" "$what" "$code"
}
BODY='<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:"><d:prop><d:resourcetype/><d:getcontentlength/></d:prop></d:propfind>'
echo "Lépés                                          Válasz (2xx = jó)"
step "1. mappa lekérdezése (PROPFIND, Depth 0)"     -X PROPFIND -H "Depth: 0" -H "Content-Type: application/xml" --data "$BODY" "$URL/"
step "2a. feltöltés ponttal: .skykeep-probe.part"   -X PUT --data-binary "Skykeep" "$URL/.skykeep-probe.part"
step "2b. átnevezés: .skykeep-probe (MOVE)"         -X MOVE -H "Destination: $URL/.skykeep-probe" -H "Overwrite: T" "$URL/.skykeep-probe.part"
step "3a. feltöltés pont nélkül: skykeep-probe.part" -X PUT --data-binary "Skykeep" "$URL/skykeep-probe.part"
step "3b. átnevezés: skykeep-probe (MOVE)"          -X MOVE -H "Destination: $URL/skykeep-probe" -H "Overwrite: T" "$URL/skykeep-probe.part"
step "4. almappa létrehozása (MKCOL)"               -X MKCOL "$URL/skykeep-probe-mappa/"
step "5. listázás (PROPFIND, Depth 1)"              -X PROPFIND -H "Depth: 1" -H "Content-Type: application/xml" --data "$BODY" "$URL/"
echo "Takarítás (csak a próbafájlok):"
for f in .skykeep-probe .skykeep-probe.part skykeep-probe skykeep-probe.part skykeep-probe-mappa/; do
  step "   törlés: $f" -X DELETE "$URL/$f"
done
unset PASS
