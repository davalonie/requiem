"""The inside of requiem-backup.sh (#102): runs in Requiem's own image, with Python's library only.

  plan    reads `docker compose config --format json` and writes the read-only mounts the copy needs, one a line
  copy    writes the whole copy, a .tar.gz, to the standard output; it never writes to the installation
  check   reads a copy from the standard input, compares every file with the list inside, and says what it holds

Messages for the person go to the standard error, in Spanish as in the rest of the tools. It has to work with the image
that is already installed, also an older one: that is why requiem-backup.sh carries it whole.
"""
import csv
import gzip
import hashlib
import io
import json
import os
import re
import shutil
import sqlite3
import stat
import subprocess
import sys
import tarfile
import time
import urllib.parse
import zlib
from pathlib import Path

FORMAT = 1
IN, OUT, WORK, KEY = Path("/in"), Path("/out"), Path("/work"), Path("/key")
AUDIO = {"aac", "aif", "aiff", "alac", "ape", "dsf", "flac", "m4a", "m4b", "mka", "mp3", "mpc", "oga", "ogg", "opus", "wav", "weba",
         "webm", "wma", "wv"}
COMPOSE = ("compose.yaml", "compose.yml", "docker-compose.yaml", "docker-compose.yml")
# AES-256 with a password: what any computer with OpenSSL opens again without Requiem.
CIPHER = ["openssl", "enc", "-aes-256-cbc", "-pbkdf2", "-iter", "600000", "-pass", f"file:{KEY}"]
MARGIN = 32 << 20


class Problem(Exception):
    """Something the person can understand and solve."""


def say(text):
    print(text, file=sys.stderr, flush=True)


def size(n):
    for unit in ("bytes", "KB", "MB", "GB"):
        if n < 1000 or unit == "GB":
            return (f"{n} {unit}" if unit == "bytes" else f"{n:.1f} {unit}").replace(".", ",")
        n /= 1000


# --- plan ------------------------------------------------------------------------------------------------------------


def mounts(config, project):
    """[(type, source, target)] of what goes into the copy, as Compose resolved it."""
    services, named = config.get("services", {}), config.get("volumes") or {}
    music = services.get("music")
    if not music:
        raise Problem("Aquí no hay una instalación de Requiem: falta el servicio «music» en los ficheros Compose.")

    def of(service, target):
        """The volume of `service` at `target`, and the ones inside it."""
        return [v for v in service.get("volumes", []) if v["target"] == target or v["target"].startswith(target + "/")]

    environment = music.get("environment") or {}
    wanted = [(v, target, name) for target, name in (
        (environment.get("REQUIEM_DATA_DIR") or "/app/data", "data"), (environment.get("MUSIC_DIR") or "/music", "music"),
        (environment.get("MUSIC_KEYS_DIR") or "/keys", "keys"), ("/app/config", "config")) for v in of(music, target)]
    if not any(name == "data" for _, _, name in wanted):
        raise Problem("El servicio «music» no dice en qué carpeta guarda sus datos.")
    navidrome = services.get("navidrome")
    if navidrome:
        target = (navidrome.get("environment") or {}).get("ND_DATAFOLDER") or "/data"
        wanted += [(v, target, "navidrome") for v in of(navidrome, target)]
    found = [("bind", project, f"{IN}/project")]
    for volume, target, name in wanted:
        kind, source = volume.get("type", "bind"), volume.get("source")
        if kind == "volume":
            source = (named.get(source) or {}).get("name") or source
        if kind in ("bind", "volume") and source:
            found.append((kind, source, f"{IN}/{name}{volume['target'][len(target):]}"))
    return sorted(found, key=lambda m: m[2].count("/"))


def outside(config, project):
    """Secrets that Compose takes from another folder."""
    files = [s.get("file") for s in (config.get("secrets") or {}).values() if s.get("file")]
    return [f for f in files if not Path(f).is_relative_to(Path(project) / "secrets")]


def plan(project):
    config = json.load(sys.stdin)
    for kind, source, target in mounts(config, project):
        line = io.StringIO()
        csv.writer(line, lineterminator="").writerow([f"type={kind}", f"source={source}", f"target={target}", "readonly"])
        if "\n" in line.getvalue():
            raise Problem(f"No se puede copiar una carpeta con un salto de línea en el nombre: {source!r}")
        print(line.getvalue())
    for path in outside(config, project):
        say(f"AVISO: {path} está fuera de la carpeta secrets/ y no va en la copia. Guárdalo aparte.")


# --- the databases ---------------------------------------------------------------------------------------------------


def snapshot(source, target, name):
    """A whole copy of a database, also while its program writes to it, and checked."""
    try:
        with open(source, "rb") as file:
            head = file.read(20)
    except FileNotFoundError:
        raise Problem(f"Falta la base de datos de {name}. ¿Está montado el disco de los datos?") from None
    if not head.startswith(b"SQLite format 3\0"):
        raise Problem(f"La base de datos de {name} está dañada: no es una base de SQLite.")
    shared, log = Path(f"{source}-shm"), Path(f"{source}-wal")
    try:
        for _ in range(5):
            Path(target).unlink(missing_ok=True)
            # With a journal apart (WAL), a database nobody has open cannot be read from a read-only folder: SQLite has to
            # make its files beside it. Then it is an ordinary file, as long as it is the same one before and after.
            if head[18] == 2 and not shared.exists():
                before = [os.stat(p) if p.exists() else None for p in (Path(source), log)]
                shutil.copyfile(source, target)
                if before[1]:
                    shutil.copyfile(log, f"{target}-wal")
                after = [os.stat(p) if p.exists() else None for p in (Path(source), log)]
                if shared.exists() or [s and (s.st_mtime_ns, s.st_size) for s in before] != [s and (s.st_mtime_ns, s.st_size) for s in after]:
                    Path(f"{target}-wal").unlink(missing_ok=True)
                    time.sleep(1)
                    continue
            else:
                live = sqlite3.connect(f"file:{urllib.parse.quote(str(source))}?mode=ro", uri=True, timeout=30)
                copy = sqlite3.connect(target)
                try:
                    live.backup(copy)   # In one step: one moment of the database, and its program goes on.
                finally:
                    copy.close()
                    live.close()
            break
        else:
            raise Problem(f"La base de datos de {name} no deja de cambiar. Vuelve a intentarlo en un momento.")
        db = sqlite3.connect(target)
        try:
            db.execute("PRAGMA journal_mode=DELETE").fetchall()
            # Navidrome orders some names with a rule of its own; what matters here is that every page can be read.
            db.create_collation("NATURALSORT", lambda a, b: (a > b) - (a < b))
            faults = [row[0] for row in db.execute("PRAGMA quick_check(3)")]
        finally:
            db.close()
    except sqlite3.DatabaseError as error:
        if "full" in str(error):
            raise Problem("No queda espacio en el disco de Docker para copiar las bases de datos.") from None
        raise Problem(f"La base de datos de {name} está dañada o no se puede leer ({error}). No se ha hecho la copia.") from None
    if faults != ["ok"]:
        raise Problem(f"La base de datos de {name} está dañada ({" ".join(faults[0].split())}). No se ha hecho la copia.")
    return target


# --- the songs -------------------------------------------------------------------------------------------------------


def walk(root):
    """Every file under the music folder, as (path inside it, its stat), without following links."""
    pending = [""]
    while pending:
        folder = pending.pop()
        try:
            entries = sorted(os.scandir(root / folder), key=lambda e: e.name)
        except FileNotFoundError:
            continue
        for entry in entries:
            path = f"{folder}/{entry.name}" if folder else entry.name
            try:
                if entry.is_dir(follow_symlinks=False):
                    pending.append(path)
                elif entry.is_symlink() or entry.is_file(follow_symlinks=False):
                    yield path, entry.stat(follow_symlinks=False)
            except FileNotFoundError:   # Removed while it was being looked at.
                continue


def suffix(path):
    return path.rsplit(".", 1)[-1].lower() if "." in path.rsplit("/", 1)[-1] else ""


def catalogue(requiem, navidrome):
    """What the databases know: {path: source} with the path inside the music folder, {path: song}, and the folder of
    each library with how many songs it should have. Libraries that are somewhere else come apart."""
    records, songs, expected, elsewhere = {}, {}, {}, []
    if not navidrome:
        return records, songs, expected, elsewhere
    nd = sqlite3.connect(navidrome)
    nd.row_factory = sqlite3.Row
    folders = {}
    top = "/music"
    for row in nd.execute("SELECT id, path FROM library"):
        path = os.path.normpath(row["path"])
        if path == top or path.startswith(top + "/"):
            folders[row["id"]] = path[len(top):].lstrip("/")
        else:
            elsewhere.append(path)
    inside = lambda library, path: "/".join(filter(None, (folders[library], path)))  # noqa: E731
    for row in nd.execute("SELECT id, path, title, artist, album, library_id, missing FROM media_file"):
        if row["library_id"] not in folders:
            continue
        path = row["path"].removeprefix(f"{top}/{folders[row['library_id']]}/")
        songs[inside(row["library_id"], path)] = {"id": row["id"], "title": row["title"], "artist": row["artist"], "album": row["album"]}
        if not row["missing"]:
            expected[folders[row["library_id"]]] = expected.get(folders[row["library_id"]], 0) + 1
    nd.close()
    rq = sqlite3.connect(requiem)
    for library, source, path in rq.execute("SELECT l.navidrome_library_id, p.source, p.path FROM publication_intents p JOIN "
                                            "libraries l ON l.id = p.library_id ORDER BY p.created_at_ms"):
        if library in folders:
            records.setdefault(inside(library, path), []).append(source)
    rq.close()
    return records, songs, expected, elsewhere


def video(source):
    return source[8:] if source and source.startswith("youtube:") else None


def choose(files, records, songs, everything):
    """Which files go in, and the list of songs. A file is the same one under all its names (hard links): what Requiem
    knows of one of them holds for all. Only what surely comes from YouTube stays out; in doubt, it goes in."""
    groups, stored = {}, {}
    for path, st in files.items():
        groups.setdefault((st.st_dev, st.st_ino), []).append(path)
        if path.startswith(".store/youtube-"):
            stored[path[15:26]] = st.st_size
    chosen, origin = set(), {}
    for paths in groups.values():
        size_of = files[paths[0]].st_size
        sources = [s for p in paths for s in records.get(p, [])[-1:]]
        sources += [f"youtube:{p[15:26]}" for p in paths if p.startswith(".store/youtube-")]
        # Somebody put another file under the name of a saved song: it is not the one YouTube gives.
        replaced = any(stored.get(video(s), size_of) != size_of for s in sources)
        again = bool(sources) and all(map(video, sources)) and not replaced
        for path in paths:
            origin[path] = None if replaced else next(iter(sources), None)
        if everything or not again:
            chosen.update(paths)
    index = [{"path": path, "source": origin[path], "video": video(origin[path]), "included": path in chosen, "present": True,
              **songs.get(path, {})}
             for path in sorted(files) if suffix(path) in AUDIO and not path.startswith(".store/")]
    # The ones Navidrome remembers and are not in the folder, as after restoring a copy without them.
    gone = [{"path": path, "source": records[path][-1], "video": video(records[path][-1]), "included": False, "present": False, **song}
            for path, song in sorted(songs.items()) if path not in files and path in records]
    return chosen, index + gone


def verify_disk(files, expected, allow):
    """A disk that is not mounted looks like an empty folder, and the copy would look complete."""
    for library, count in sorted(expected.items()):
        inside = f"{library}/" if library else ""
        if not any(p.startswith(inside) and suffix(p) in AUDIO for p in files):
            where = f"music/{library}".rstrip("/")
            text = f"Navidrome conoce {count} canciones en {where}, pero la carpeta está vacía."
            if not allow:
                raise Problem(f"{text} ¿Está montado el disco de la música? No se ha hecho la copia. "
                              "Si de verdad está vacía, repite con --aunque-falte-musica.")
            say(f"AVISO: {text}")


# --- the archive -----------------------------------------------------------------------------------------------------


class Hashed:
    """A file that is being read, and its SHA-256."""

    def __init__(self, file):
        self.file, self.hash = file, hashlib.sha256()

    def read(self, n=-1):
        data = self.file.read(n)
        self.hash.update(data)
        return data


class Archive:
    def __init__(self, out):
        # Songs are compressed already: a higher level only takes longer.
        self.tar = tarfile.open(fileobj=out, mode="w|gz", format=tarfile.PAX_FORMAT, compresslevel=1, errorlevel=2)
        self.sums, self.names, self.folders = {}, {}, set()

    def folder(self, path, name):
        if name in self.folders or not name:
            return
        self.folders.add(name)
        info = self.tar.gettarinfo(path, name)
        self.tar.addfile(info)

    def file(self, path, name, like=None):
        """`like`: whose owner and permissions it takes, when `path` is only a copy made here."""
        st = os.lstat(path)
        info = tarfile.TarInfo(name)
        owner = os.stat(like) if like else st
        info.mode, info.uid, info.gid, info.mtime = stat.S_IMODE(owner.st_mode), owner.st_uid, owner.st_gid, int(st.st_mtime)
        if stat.S_ISLNK(st.st_mode):
            info.type, info.linkname = tarfile.SYMTYPE, os.readlink(path)
            return self.tar.addfile(info)
        first = self.names.setdefault((st.st_dev, st.st_ino), name) if st.st_nlink > 1 and not like else name
        if first != name:
            info.type, info.linkname = tarfile.LNKTYPE, first
            return self.tar.addfile(info)
        with open(path, "rb") as file:
            info.size = os.fstat(file.fileno()).st_size
            reader = Hashed(file)
            try:
                self.tar.addfile(info, reader)
            except OSError as error:
                raise Problem(f"{name} ha cambiado o no se puede leer mientras se copiaba ({error}). Vuelve a intentarlo.") from None
        self.sums[name] = reader.hash.hexdigest()
        return None

    def text(self, name, text, owner, listed=True):
        data = text.encode("utf-8", "surrogateescape")
        info = tarfile.TarInfo(name)
        info.size, info.mode, info.uid, info.gid, info.mtime = len(data), 0o600, owner.st_uid, owner.st_gid, int(time.time())
        self.tar.addfile(info, io.BytesIO(data))
        if listed:
            self.sums[name] = hashlib.sha256(data).hexdigest()

    def tree(self, root, name, skip=lambda path: False):
        """A folder as it is, apart from what `skip` leaves out."""
        self.folder(root, name)
        for entry in sorted(os.scandir(root), key=lambda e: e.name):
            if skip(f"{name}/{entry.name}"):
                continue
            if entry.is_dir(follow_symlinks=False):
                self.tree(entry.path, f"{name}/{entry.name}", skip)
            elif entry.is_file(follow_symlinks=False) or entry.is_symlink():
                self.file(entry.path, f"{name}/{entry.name}")


def compose_files(project):
    """The Compose files in use, inside the project, and the ones that are elsewhere."""
    listed, separator = os.environ.get("COMPOSE_FILE"), os.environ.get("COMPOSE_PATH_SEPARATOR")
    env = project / ".env"
    values = dict(re.findall(r"^\s*(?:export\s+)?(COMPOSE_FILE|COMPOSE_PATH_SEPARATOR)\s*=\s*[\"']?([^\"'\s#]+)", env.read_text(errors="replace"),
                             re.M)) if env.is_file() else {}
    listed, separator = listed or values.get("COMPOSE_FILE"), separator or values.get("COMPOSE_PATH_SEPARATOR") or ":"
    if listed:
        names = listed.split(separator)
    else:
        base = next((n for n in COMPOSE if (project / n).is_file()), None)
        override = base and base.replace(".y", ".override.y")
        names = [n for n in (base, override) if n and (project / n).is_file()]
    real = Path(os.environ.get("REQUIEM_PROJECT", "/"))
    inside, away = [], []
    for name in names:
        path = Path(os.path.normpath(real / name))
        if path.is_relative_to(real) and (project / path.relative_to(real)).is_file():
            inside.append(str(path.relative_to(real)))
        else:
            away.append(str(path))
    return inside, away


README = """Copia de Requiem del {date}.

Para restaurarla, en una carpeta vacía:

  1. tar -xzf esta-copia.tar.gz -C la-carpeta
  2. Si en .env están MUSIC_RUNTIME_DIR o MUSIC_DIR, quita esas dos líneas para usar la música y los datos de
     la-carpeta/runtime, o mueve allí lo que hay dentro de runtime/.
  3. docker compose up -d --wait

{songs}
La lista de todas las canciones, con su ruta y su vídeo, está en backup/songs.json.
Esta copia lleva contraseñas y claves: quien la tenga puede entrar en tu Requiem.
Guía completa: https://github.com/davalonie/requiem/blob/main/docs/installation.md#backing-up
"""


def copy(everything, allow):
    data, nd, music, project = IN / "data", IN / "navidrome", IN / "music", IN / "project"
    bundled, has_music = nd.is_dir(), music.is_dir()
    bases = [data / "requiem.db"] + ([nd / "navidrome.db"] if bundled else [])
    need = sum(p.stat().st_size for b in bases for p in (b, Path(f"{b}-wal")) if p.exists())
    if shutil.disk_usage(WORK).free < need + MARGIN:
        raise Problem(f"No queda espacio en el disco de Docker: hacen falta {size(need + MARGIN)} para copiar las bases de datos.")
    # Requiem's first: an account Navidrome has and Requiem does not know yet harms nobody, and the other way round would.
    requiem = snapshot(data / "requiem.db", WORK / "requiem.db", "Requiem")
    navidrome = snapshot(nd / "navidrome.db", WORK / "navidrome.db", "Navidrome") if bundled else None
    if not (data / "credential.key").is_file():
        raise Problem("Falta credential.key junto a la base de datos de Requiem. Sin esa clave la copia no serviría.")

    records, songs, expected, elsewhere = catalogue(requiem, navidrome)
    files = {p: st for p, st in walk(music) if not p.startswith(".store/.import-")} if has_music else {}
    if has_music:
        verify_disk(files, expected, allow)
    chosen, index = choose(files, records, songs, everything)
    seen, weight = set(), 0
    for path in chosen:
        st = files[path]
        if (st.st_dev, st.st_ino) not in seen:
            seen.add((st.st_dev, st.st_ino))
            weight += st.st_size
    if shutil.disk_usage(OUT).free < weight + need + MARGIN:
        raise Problem(f"No hay espacio donde va la copia: hacen falta {size(weight + need + MARGIN)} y quedan {size(shutil.disk_usage(OUT).free)}.")

    warnings = [f"La biblioteca {path} de Navidrome está fuera de la carpeta de la música y no va en la copia." for path in elsewhere]
    if not bundled:
        warnings.append("Tu Navidrome es aparte: sus cuentas, listas y música no van en esta copia. Cópialo por su lado.")
    compose, away = compose_files(project)
    warnings += [f"El fichero Compose {path} está fuera de la carpeta y no va en la copia." for path in away]
    links = sum(stat.S_ISLNK(st.st_mode) for st in files.values())
    if links:
        warnings.append(f"Hay {links} enlaces simbólicos entre la música: va el enlace, no lo que hay al otro lado.")
    summary = {"songs_inside": sum(s["included"] for s in index), "songs_again": sum(not s["included"] and s["present"] for s in index),
               "songs_gone": sum(not s["present"] for s in index), "music_bytes": weight, "warnings": warnings,
               "encrypted": KEY.is_file(), "everything": everything}

    out, cipher = sys.stdout.buffer, None
    if KEY.is_file():
        cipher = subprocess.Popen([*CIPHER, "-salt"], stdin=subprocess.PIPE)
        out = cipher.stdin
    archive = Archive(out)
    owner = data.stat()
    again = summary["songs_again"]
    archive.text("backup/README.txt", README.format(date=time.strftime("%Y-%m-%d %H:%M UTC", time.gmtime()), songs="Lleva toda la música.\n" if everything or not again
                 else f"No lleva {again} canciones que vinieron de YouTube. Requiem puede volver a descargarlas (desde la 1.0.0-rc.5):\n"
                 "Más > Recuperar canciones.\n"), owner)
    archive.text("backup/songs.json", json.dumps({"format": FORMAT, "songs": index}, indent=1), owner)
    for name in [*compose, ".env"]:
        if (project / name).is_file():
            archive.file(project / name, name)
    for name in ("config", "secrets"):
        # The folder Compose mounts, which may not be the one of the project.
        folder = IN / name if (IN / name).is_dir() else project / name
        if folder.is_dir():
            archive.tree(folder, name)
    for name in ("data", "navidrome", "keys"):
        if (IN / name).is_dir():
            archive.folder(IN / name, f"runtime/{name}")
    archive.file(requiem, "runtime/data/requiem.db", like=data / "requiem.db")
    archive.file(data / "credential.key", "runtime/data/credential.key")
    if (IN / "keys").is_dir():
        archive.tree(IN / "keys", "runtime/keys")
    if bundled:
        archive.file(navidrome, "runtime/navidrome/navidrome.db", like=nd / "navidrome.db")
        # Covers that people uploaded, and whatever else it keeps that it could not make again.
        archive.tree(nd, "runtime/navidrome", lambda p: p.startswith("runtime/navidrome/navidrome.db")
                     or p in ("runtime/navidrome/cache", "runtime/navidrome/backup", "runtime/navidrome/lost+found"))
    if has_music:
        archive.folder(music, "runtime/music")
        for entry in sorted(os.scandir(music), key=lambda e: e.name):
            if entry.is_dir(follow_symlinks=False) and entry.name != "lost+found":
                archive.folder(entry.path, f"runtime/music/{entry.name}")
        for path in sorted(chosen):
            for parent in reversed(Path(path).parents[:-1]):
                archive.folder(music / parent, f"runtime/music/{parent}")
            try:
                archive.file(music / path, f"runtime/music/{path}")
            except FileNotFoundError:
                say(f"AVISO: {path} se ha quitado mientras se copiaba.")
    archive.text("backup/files.json", json.dumps({"format": FORMAT, "sha256": archive.sums, "summary": summary}), owner, listed=False)
    archive.tar.close()
    if cipher:
        cipher.stdin.close()
        if cipher.wait():
            raise Problem("No se pudo cifrar la copia.")
    else:
        out.flush()


def check():
    """Reads the whole copy once, as restoring it would."""
    source, cipher = sys.stdin.buffer, None
    if KEY.is_file():
        cipher = subprocess.Popen([*CIPHER, "-d"], stdin=sys.stdin.buffer, stdout=subprocess.PIPE)
        source = cipher.stdout
    found, listed = {}, None
    try:
        # Apart from the archive, so that gzip's own sum, after the last file, is read and compared too.
        packed = gzip.GzipFile(fileobj=source)
        with tarfile.open(fileobj=packed, mode="r|") as tar:
            for member in tar:
                if not member.isreg():
                    if member.islnk() and member.linkname not in found:
                        raise Problem(f"La copia no está bien: {member.name} depende de un archivo que no lleva.")
                    continue
                reader = Hashed(tar.extractfile(member))
                whole = b"" if member.name == "backup/files.json" else None
                while block := reader.read(1 << 20):
                    whole = whole + block if whole is not None else None
                if whole is not None:
                    listed = json.loads(whole)
                else:
                    found[member.name] = reader.hash.hexdigest()
        while packed.read(1 << 20):
            pass
    except (tarfile.TarError, OSError, EOFError, ValueError, zlib.error) as error:
        raise Problem(f"La copia no se ha escrito bien ({error}).") from None
    if cipher and cipher.wait():
        raise Problem("La copia cifrada no se puede abrir con esa contraseña.")
    if not listed or listed["sha256"] != found:
        raise Problem("La copia no está completa.")
    summary = listed["summary"]
    print(f"Canciones dentro: {summary['songs_inside']} ({size(summary['music_bytes'])})")
    print(f"Habrá que volver a descargarlas: {summary['songs_again']}" + (" (la lista va en backup/songs.json)" if summary["songs_again"] else ""))
    if summary["songs_gone"]:
        print(f"Ya no estaban en la carpeta: {summary['songs_gone']} (también apuntadas)")
    for warning in summary["warnings"]:
        say(f"AVISO: {warning}")


def main():
    action, *options = sys.argv[1:]
    try:
        if action == "plan":
            plan(os.environ["REQUIEM_PROJECT"])
        elif action == "copy":
            copy("--con-musica" in options, "--aunque-falte-musica" in options)
        else:
            check()
    except Problem as problem:
        say(f"ERROR: {problem}")
        return 1
    except PermissionError as error:
        say(f"ERROR: no se puede leer {error.filename}.")
        return 1
    except BrokenPipeError:
        say("ERROR: no se ha podido seguir escribiendo la copia. ¿Queda espacio?")
        return 1
    return 0


if __name__ == "__main__":
    # Not sys.exit: a broken output would be complained about again while closing.
    code = main()
    sys.stderr.flush()
    os._exit(code) if code else sys.exit(0)
