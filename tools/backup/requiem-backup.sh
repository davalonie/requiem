#!/usr/bin/env bash
# A whole copy of a Requiem installation in one .tar.gz, while it runs or stopped (#102).
# Guide: https://github.com/davalonie/requiem/blob/main/docs/installation.md#backing-up
#
# It needs Docker and nothing else: the work is done by the image that is already installed, which sees your folders
# read-only and has no network. It never asks anything, so cron or systemd can run it: it ends with 0 only when the copy
# is written and checked.
set -euo pipefail
umask 077

usage() {
    cat <<'TEXT'
Uso: requiem-backup.sh [opciones]

Crea una copia de Requiem en un solo .tar.gz, sin pararlo: cuentas, listas, favoritos, historial, claves,
configuración y las canciones que no se pueden volver a descargar.

  --con-musica             mete toda la música, también la que vino de YouTube
  --salida CARPETA         dónde dejar la copia (si no, backups/ junto a compose.yaml)
  --cifrar ARCHIVO         cifra la copia con la contraseña de la primera línea de ese archivo
  --carpeta CARPETA        la instalación (si no, la carpeta de este programa)
  --aunque-falte-musica    sigue aunque una biblioteca con canciones esté vacía
TEXT
}
fail() { echo "ERROR: $*" >&2; exit 1; }

folder='' out='' key='' options=()
while [[ $# -gt 0 ]]; do
    case $1 in
        --con-musica | --aunque-falte-musica) options+=("$1") ;;
        --salida | --cifrar | --carpeta)
            [[ -n ${2:-} ]] || fail "falta decir qué va después de $1"
            case $1 in --salida) out=$2 ;; --cifrar) key=$2 ;; *) folder=$2 ;; esac
            shift ;;
        -h | --help) usage; exit 0 ;;
        *) usage >&2; fail "no conozco la opción $1" ;;
    esac
    shift
done

command -v docker >/dev/null || fail "no encuentro Docker"
folder=$(cd "${folder:-$(dirname "$0")}" 2>/dev/null && pwd -P) || fail "no existe la carpeta de la instalación"
if [[ -n $key ]]; then
    [[ -s $key ]] || fail "el archivo de la contraseña, $key, no existe o está vacío"
    key=$(cd "$(dirname "$key")" && pwd -P)/$(basename "$key")
fi
out=${out:-$folder/backups}
mkdir -p "$out" || fail "no se puede crear $out"
out=$(cd "$out" && pwd -P)
cd "$folder"

config=$(docker compose config --format json) || fail "Docker Compose no entiende los ficheros de $folder"
container=$(docker compose ps -aq music 2>/dev/null | head -n 1)
image=${container:+$(docker inspect -f '{{.Image}}' "$container" 2>/dev/null || true)}
# Without a container, the image of the Compose files.
[[ -n $image ]] || image=$(docker compose config --images init 2>/dev/null | head -n 1)
docker image inspect "$image" >/dev/null 2>&1 || fail "la imagen de Requiem ($image) no está descargada: docker compose pull"

program() { cat "$(dirname "${BASH_SOURCE[0]}")/requiem_backup.py"; }
code=$(program)
name=requiem-backup-$$-$RANDOM
partial=''
# shellcheck disable=SC2329 # Called by the trap.
clean() {
    docker rm -fv "$name" >/dev/null 2>&1 || true
    [[ -z $partial ]] || rm -f "$partial"
}
trap clean EXIT
trap 'exit 130' INT TERM HUP
# Root inside, but only to read: no other permission, no network, and nothing it prints is kept in Docker's log.
run() {
    docker run --rm -i --name "$name" --pull never --network none --read-only --user 0:0 --cap-drop ALL \
        --cap-add DAC_READ_SEARCH --security-opt no-new-privileges --log-driver none --no-healthcheck --pids-limit 64 \
        --memory 512m --cpu-shares 256 -e "REQUIEM_PROJECT=$folder" -e COMPOSE_FILE -e COMPOSE_PATH_SEPARATOR \
        "${mounts[@]}" --entrypoint python3 "$image" -I -X utf8 -c "$code" "$@"
}

mounts=(-e SQLITE_TMPDIR=/work)
plan=$(run plan <<<"$config") || exit 1
mounts+=(-v /work --mount "\"type=bind\",\"source=${out//\"/\"\"}\",target=/out,readonly")
extension=tar.gz
if [[ -n $key ]]; then
    mounts+=(--mount "\"type=bind\",\"source=${key//\"/\"\"}\",target=/key,readonly")
    extension=tar.gz.enc
fi
final=$out/requiem-$(date +%Y-%m-%d-%H%M%S).$extension
# Only what opens and compares the finished copy, without your folders.
checking=("${mounts[@]}")
while IFS= read -r mount; do mounts+=(--mount "$mount"); done <<<"$plan"

partial=$(mktemp "$out/.requiem-a-medias-XXXXXX") || fail "no se puede escribir en $out"
run copy "${options[@]}" </dev/null >"$partial" || fail "no se ha hecho la copia"
mounts=("${checking[@]}")
summary=$(run check <"$partial") || fail "la copia no ha pasado la comprobación y se ha borrado"
sync "$partial" 2>/dev/null || true
mv -n "$partial" "$final"
partial=''
bytes=$(wc -c <"$final")
echo "Copia hecha y comprobada: $final"
echo "$summary"
if ((bytes < 1000000)); then echo "Ocupa: $((bytes / 1000 + 1)) KB"; else echo "Ocupa: $((bytes / 1000000)),$((bytes / 100000 % 10)) MB"; fi
if [[ -n $key ]]; then
    echo "Está cifrada. Sin la contraseña no se puede abrir: guárdala en otro sitio."
else
    echo "Lleva contraseñas y claves sin cifrar: guárdala donde solo entres tú, o usa --cifrar."
fi
