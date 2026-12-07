"""Linux filesystem operations anchored to open directory descriptors.

Never resolve symlinks, guess a file by tags, or fall back to another library.
Only a dedicated music tree may be configured. Other host paths must not be
mounted into the container. Untrusted processes must not own its parent mount.

Each song is kept once, in the common store (`<music>/.store`, outside every
Navidrome library), named after where it came from. A library holds a hard link
to it for each song its user saved (#18): removing a song removes that link, and
the stored copy goes when no library links it any more.
"""
import asyncio
import os
import re
import shutil
import stat
import uuid
from contextlib import contextmanager, nullcontext
from pathlib import Path

from config import MUSIC_DIR

STORE = ".store"
_KEY = re.compile(r"(youtube|http|upload)-[A-Za-z0-9_-]{1,64}")
_SUFFIX = re.compile(r"\.[a-z0-9]{2,5}")


def store_root() -> Path:
    return Path(MUSIC_DIR) / STORE


def store_key(origin: str, ident: str) -> str:
    """The stored copy's name: a YouTube video keeps its id; anything else, a fingerprint of its id."""
    if origin == "youtube" and re.fullmatch(r"[A-Za-z0-9_-]{11}", ident):
        return "youtube-" + ident
    import hashlib
    return f"{origin}-" + hashlib.sha256(ident.encode()).hexdigest()[:40]


async def run_blocking(fn, *args, **kwargs):
    """Keep enclosing reservations/staging alive until a disk worker finishes."""
    task = asyncio.create_task(asyncio.to_thread(fn, *args, **kwargs))
    try:
        return await asyncio.shield(task)
    except asyncio.CancelledError:
        while not task.done():
            try:
                await asyncio.shield(task)
            except asyncio.CancelledError:
                continue
        try:
            task.result()
        finally:
            raise asyncio.CancelledError() from None


def library_root(library_path: str | None, music_dir: str | None = None) -> Path:
    root = Path(music_dir or MUSIC_DIR)
    candidate = Path(library_path) if library_path else root
    if not root.is_absolute() or not candidate.is_absolute() or ".." in candidate.parts:
        raise ValueError("invalid library root")
    candidate.relative_to(root)  # lexical check only: traversal below uses NOFOLLOW
    return candidate


@contextmanager
def directory(path: Path, *, create: bool = False):
    if not path.is_absolute() or ".." in path.parts:
        raise ValueError("absolute contained directory required")
    fd = os.open("/", os.O_RDONLY | os.O_DIRECTORY)
    try:
        for part in path.parts[1:]:
            if create:
                try:
                    os.mkdir(part, mode=0o700, dir_fd=fd)
                except FileExistsError:
                    pass
            child = os.open(part, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=fd)
            os.close(fd)
            fd = child
        yield fd
    finally:
        os.close(fd)


def relative_file(root: Path, reported: str) -> Path:
    p = Path(reported)
    if ".." in p.parts or not reported or "\x00" in reported:
        raise ValueError("invalid music path")
    if p.is_absolute():
        p = p.relative_to(root)
    if not p.parts or p.name in {"", ".", ".."}:
        raise ValueError("invalid music path")
    return p


def _stored_name(st) -> str | None:
    """The store entry a hard-linked library file belongs to, or None: a file linked anywhere else is not ours."""
    try:
        with directory(store_root()) as fd:
            for entry in os.scandir(fd):
                other = os.stat(entry.name, dir_fd=fd, follow_symlinks=False)
                if (other.st_dev, other.st_ino) == (st.st_dev, st.st_ino) and stat.S_ISREG(other.st_mode):
                    return entry.name
    except FileNotFoundError:
        return None
    return None


def _library_file(fd: int, name: str):
    """A regular file of a library: its own (one link) or a link to the store. Returns (stat, store entry)."""
    st = os.stat(name, dir_fd=fd, follow_symlinks=False)
    if not stat.S_ISREG(st.st_mode):
        raise ValueError("not a regular music file")
    if st.st_nlink == 1:
        return st, None
    stored = _stored_name(st)
    if stored is None:
        raise ValueError("not a library music file")
    return st, stored


class SharedSong(Exception):
    """The song is in another library too, so it is not removed (#18). Lifted by #44 once Navidrome fixes it."""


def unlink_music(root: Path, reported: str) -> Path:
    """Remove a song from one library; its stored copy goes when no library links it any more.

    A song another library also has is not removed: Navidrome (0.65 and earlier) would take that library's copy for
    the removed one and give it the removed song's id, so its playlists, favourites and ratings would lose it. Until
    Navidrome stops matching moves across libraries (navidrome/navidrome#6587) only songs nobody else has go."""
    rel = relative_file(root, reported)
    with directory(root / rel.parent) as fd:
        st, stored = _library_file(fd, rel.name)
        if stored and st.st_nlink > 2:   # the store's link, this library's, and another library's
            raise SharedSong(reported)
        # unlink never follows the final component, including a concurrent swap.
        os.unlink(rel.name, dir_fd=fd)
    if stored:
        _release(stored, st)
    return root / rel


def _release(stored: str, st=None):
    """Drop a stored copy that no library links. Another library linking it meanwhile keeps the audio: a hard link
    holds the data, and its file simply stops being a store link."""
    with directory(store_root()) as fd:
        try:
            now = os.stat(stored, dir_fd=fd, follow_symlinks=False)
        except FileNotFoundError:
            return
        if now.st_nlink == 1 and (st is None or (now.st_dev, now.st_ino) == (st.st_dev, st.st_ino)):
            os.unlink(stored, dir_fd=fd)


def sweep_store() -> int:
    """At start-up, before any request: stored copies no library links (an import stopped between storing and
    linking). Returns how many were removed."""
    removed = 0
    try:
        with directory(store_root()) as fd:
            for entry in list(os.scandir(fd)):
                st = os.stat(entry.name, dir_fd=fd, follow_symlinks=False)
                if entry.name.startswith(".import-") or (stat.S_ISREG(st.st_mode) and st.st_nlink == 1):
                    os.unlink(entry.name, dir_fd=fd)
                    removed += 1
    except FileNotFoundError:
        return 0
    return removed


def private_file_exists(root: Path, reported: str) -> bool:
    """Check a recorded publication without following any symlink or opening it."""
    rel = relative_file(root, reported)
    try:
        with directory(root / rel.parent) as fd:
            _library_file(fd, rel.name)
            return True
    except FileNotFoundError:
        return False


def _stored(fd: int, key: str) -> str | None:
    for entry in os.scandir(fd):
        name, dot, suffix = entry.name.partition(".")
        if name == key and dot and _SUFFIX.fullmatch("." + suffix):
            if stat.S_ISREG(os.stat(entry.name, dir_fd=fd, follow_symlinks=False).st_mode):
                return entry.name
    return None


def stored(key: str) -> bool:
    """Whether a song is already in the store (saved by anyone)."""
    if not _KEY.fullmatch(key):
        raise ValueError("invalid store key")
    try:
        with directory(store_root()) as fd:
            return _stored(fd, key) is not None
    except FileNotFoundError:
        return False


def _link(store_fd: int, stored_name: str, root: Path, artist: str, stem: str, final_guard, record_intent) -> str:
    if any(Path(s).name != s or s in {"", ".", ".."} for s in (artist, stem)):
        raise ValueError("invalid filename")
    with directory(root):
        pass  # roots must already exist; do not create arbitrary host trees
    with directory(root / artist, create=True) as fd:
        # UUID filenames preserve older downloads and prevent overwrite races.
        name = f"{stem[:180]} [{uuid.uuid4().hex}]{Path(stored_name).suffix}"
        # Commit the destination before linking. A restart can distinguish an unfinished intention from a
        # published but not yet indexed file. Do not nest this database write inside final_guard's transaction.
        if record_intent:
            record_intent(str(root / artist / name))
        with final_guard():
            os.link(stored_name, name, src_dir_fd=store_fd, dst_dir_fd=fd, follow_symlinks=False)
            os.fsync(fd)
    return str(root / artist / name)


def link_stored(key: str, root: Path, artist: str, stem: str, final_guard=nullcontext, record_intent=None) -> str | None:
    """Add a song already in the store to a library, without fetching it again. None when it is not stored."""
    if not _KEY.fullmatch(key):
        raise ValueError("invalid store key")
    with directory(store_root(), create=True) as sfd:
        name = _stored(sfd, key)
        if name is None:
            return None
        return _link(sfd, name, root, artist, stem, final_guard, record_intent)


def publish(staged: Path, root: Path, artist: str, stem: str, final_guard=nullcontext, record_intent=None,
            key: str | None = None) -> str:
    """Store a tagged private staging file once and link it into the library; never open an existing library file.

    `key` names the song in the store, so a second library saving it shares the same copy; without one (an upload)
    the copy is this library's alone. A song already stored is linked as it is. A partially written file stays
    hidden until it is renamed within the same dirfd.
    """
    key = key or "upload-" + uuid.uuid4().hex
    if not _KEY.fullmatch(key) or not _SUFFIX.fullmatch(staged.suffix.lower()):
        raise ValueError("invalid store key")
    if any(Path(s).name != s or s in {"", ".", ".."} for s in (artist, stem)):
        raise ValueError("invalid filename")
    with directory(root):
        pass  # roots must already exist; do not create arbitrary host trees
    with directory(store_root(), create=True) as sfd:
        name, created = _stored(sfd, key), False
        if name is None:
            name = key + staged.suffix.lower()
            temp = f".import-{uuid.uuid4().hex}"
            out = os.open(temp, os.O_CREAT | os.O_EXCL | os.O_WRONLY | os.O_NOFOLLOW, 0o600, dir_fd=sfd)
            try:
                with os.fdopen(out, "wb") as dst, staged.open("rb") as src:
                    shutil.copyfileobj(src, dst)
                    dst.flush()
                    os.fsync(dst.fileno())
                try:
                    # link, not rename: a copy stored meanwhile by another library is kept, never replaced.
                    os.link(temp, name, src_dir_fd=sfd, dst_dir_fd=sfd, follow_symlinks=False)
                    created = True
                except FileExistsError:
                    pass
                os.fsync(sfd)
            finally:
                try:
                    os.unlink(temp, dir_fd=sfd)
                except FileNotFoundError:
                    pass
        try:
            return _link(sfd, name, root, artist, stem, final_guard, record_intent)
        except BaseException:
            if created:
                _release(name)
            raise
