# Redox patches for the crates every COSMIC 1.12 app shares. Source this from
# a recipe script, then call:
#
#     redox_cosmic <app Cargo.toml>
#
# after the app's Cargo.lock is in place (upstream's, as tagged) and before the
# build. It reads the lock, copies the git crates listed below from the cargo
# cache at the locked revision, patches them, points the app at the copies
# with [patch] path entries, and re-locks (only the patched crates move).
#
# This replaces the jackpot51 forks the 1.0.x recipes used:
#
# - libcosmic (with its iced submodule), any revision the app locks:
#   libcosmic-redox-wayland.patch. Upstream iced gates Wayland behind the
#   `wayland_platform` cfg alias, which excluded Redox, and its Linux-only
#   target tables did too. Also the Wayland app_id on Redox.
#   libcosmic-redox-gpu.patch: wgpu limits an ES 3.0 GPU (virgl) meets, a log
#   line when the renderer falls back to tiny-skia, and popups wait for their
#   first configure before drawing.
#   libcosmic-redox-startup.patch: the system's default settings are read once per
#   app, not for every load of the theme, and no wait for a GPU id Redox can't use.
# - winit (pop-os fork, 0.31): winit-redox-wayland.patch. Winit picks
#   Wayland on Redox when its `wayland` feature is on, Orbital otherwise.
# - softbuffer (pop-os fork, tiny-skia's presenter):
#   softbuffer-redox-wayland.patch. Its Wayland backend on Redox (only Orbital
#   before), so the tiny-skia fallback can present to a Wayland surface.
# - cryoglyph (iced's text renderer, was glyphon): cryoglyph-int-attribs.patch.
#   Integer vertex attributes draw nothing on virgl over ANGLE/Metal, so all
#   text was invisible.
# - cosmic-files (the open/save dialog of term, edit, ...):
#   cosmic-files-redox.patch, the dialog's Wayland app_id on Redox too.
# - freedesktop-icons (pop-os fork): freedesktop-icons-dir-cache.patch. Icon
#   lookups stat hundreds of theme directories, each an IPC round trip on
#   Redox (seconds per app start): cache directory listings instead.
# - zruntime (crates.io, zbus 6's runtime): zruntime-redox-wait.patch. Its wait
#   for a child uses waitid(WNOWAIT), which Redox doesn't have; on Redox the
#   wait is unsupported (zbus only waits for unixexec:/ibus:/launchd: helpers).
#   zruntime-redox-connect.patch: udsd answers a non-blocking unix connect with
#   EAGAIN, never EINPROGRESS, which zruntime takes for a full backlog and retries
#   for ever (every zbus client hung connecting to the session bus); on Redox the
#   unix connect is blocking, then the socket is made non-blocking.
# - wgpu 28 (crates.io; iced's GPU renderer): wgpu-redox-gles.patch,
#   wgpu-core-redox-gles.patch, wgpu-core-deps-windows-linux-android-redox-gles.patch.
#   wgpu 28 builds its GL backend only on Windows/Linux/Android/FreeBSD, so on
#   Redox it had no backend at all and Instance::new panicked (every wgpu applet
#   aborted at start); Redox is added to the GL backend's target lists.
# - mio 1.2 (crates.io; tokio's I/O, which zbus 5 runs on): mio-redox-nonblock.patch.
#   Redox is in neither of mio's lists for making a new socket non-blocking
#   (SOCK_NONBLOCK, or fcntl after), so its sockets stayed blocking: zbus 5's read
#   of the session bus blocked a tokio worker for good, and the app library and the
#   dock's app list waited for ever on D-Bus replies that were never sent for. Redox
#   is added to the SOCK_NONBLOCK | SOCK_CLOEXEC list (relibc takes both). Its unix
#   connect is then blocking on Redox, as zruntime's: udsd answers a non-blocking
#   connect with EAGAIN (not EINPROGRESS) until the listener accepts.
# - reis (crates.io, libei for cosmic-comp's smithay): reis-redox-flags.patch.
#   No MSG_NOSIGNAL or MSG_CMSG_CLOEXEC on Redox (close-on-exec is set on the
#   received fds instead).
# - fork 0.11/0.12 (crates.io; pop-launcher, cosmic-files' daemon(), cosmic-term):
#   fork-redox.patch / fork-0.12-redox.patch (0.12 also sends with MSG_NOSIGNAL).
#   No posix_spawn/setgroups/waitid on Redox: the command builder and
#   process-group guard are left out, waits fall back to waitpid (as upstream
#   does where waitid fails); fork(), daemon(), waitpid() are unchanged.
#
# - compio-driver 0.12 (crates.io; cosmic-files' async file I/O, so term, edit
#   and files): compio-driver-redox.patch. rustix has no openat/unlinkat/
#   mkdirat/symlinkat/linkat/statat/preadv/pwritev on Redox; relibc has them,
#   so a small module calls them through libc (fsync stands in for fdatasync).
# - sctk-adwaita 0.11 (crates.io; winit's window frames): sctk-adwaita-redox-no-helpers.patch.
#   Every app started dbus-send twice, gsettings and fc-match to ask for settings
#   Redox does not have (one waited out a 100 ms timeout).
# - drm 0.14.1 -> 0.14.2 (crates.io, a version bump, not a patch): 0.14.1 uses
#   rustix 0.38, which has no major()/minor() on Redox.
#
# REDOX_COSMIC_SKIP="<patch> ...", set before the call, leaves those patches
# out (for an app that locks a revision a patch doesn't fit and doesn't
# build the code it changes).
#
# REDOX_COSMIC_EXTRA="<crate>:<version regex>:<patch path> ...", set before
# the call, patches more crates.io crates for one app only (the patch path may
# be absolute, e.g. "${COOKBOOK_RECIPE}/x.patch").
#
# Not needed any more at 1.12 (upstream has them): the wayland-rs, zbus and
# rustix forks, the wgpu-hal GLES fallback, libcosmic-spawn-exit, the trash
# crate patch (cosmic-files dropped trash).

REDOX_COSMIC_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

redox_cosmic() {
    local manifest="$1"
    local dir="${PWD}/redox-cosmic-crates"
    local cargo_home="${CARGO_HOME:-${HOME}/.cargo}"

    # Drop what an earlier run appended (the copies are made again below)
    python3 - "${manifest}" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
mark = "\n# redox-cosmic: begin\n"
if mark in s:
    s = s[:s.index(mark)] + "\n"
s = "".join(l for l in s.splitlines(True) if not l.rstrip().endswith("# redox-cosmic"))
open(p, "w").write(s.rstrip("\n") + "\n")
PY

    cargo fetch --manifest-path "${manifest}"
    # drm 0.14.1 (smithay, gbm) is built on rustix 0.38, which has no
    # major()/minor() on Redox; 0.14.2 is the same API on rustix 1
    if grep -A1 '^name = "drm"$' "$(dirname "${manifest}")/Cargo.lock" | grep -q '^version = "0.14.1"$'; then
        cargo update --manifest-path "${manifest}" -p drm@0.14.1 --precise 0.14.2
    fi
    rm -rf "${dir}"
    mkdir -p "${dir}"

    python3 - "${manifest}" "${dir}" "${cargo_home}" "${REDOX_COSMIC_DIR}" "${REDOX_COSMIC_SKIP:-}" "${REDOX_COSMIC_EXTRA:-}" <<'PY'
import glob, os, re, shutil, subprocess, sys, tarfile, tomllib

manifest, out, cargo_home, patches, skip, extra = sys.argv[1:7]
skip = set(skip.split())
lock = os.path.join(os.path.dirname(manifest), "Cargo.lock")

# repo name -> patches applied to its copy
REPOS = {
    "pop-os/libcosmic": ["libcosmic-redox-wayland.patch", "libcosmic-redox-gpu.patch",
                         "libcosmic-redox-config-watch.patch", "libcosmic-redox-config-listing.patch",
                         "libcosmic-redox-startup.patch"],
    "pop-os/winit": ["winit-redox-wayland.patch"],
    "iced-rs/cryoglyph": ["cryoglyph-int-attribs.patch"],
    "pop-os/softbuffer": ["softbuffer-redox-wayland.patch"],
    "pop-os/cosmic-files": ["cosmic-files-redox.patch"],
    "pop-os/freedesktop-icons": ["freedesktop-icons-dir-cache.patch"],
}
# crates.io crate -> [(versions the patches are for, patches applied to its copy)]
CRATES = {
    "zruntime": [(r"0\.2\.", ["zruntime-redox-wait.patch", "zruntime-redox-connect.patch"])],
    "mio": [(r"1\.2\.", ["mio-redox-nonblock.patch"])],
    "reis": [(r"0\.7\.", ["reis-redox-flags.patch"])],
    "wgpu": [(r"28\.", ["wgpu-redox-gles.patch"])],
    "wgpu-core": [(r"28\.", ["wgpu-core-redox-gles.patch"])],
    "wgpu-core-deps-windows-linux-android": [(r"28\.", ["wgpu-core-deps-windows-linux-android-redox-gles.patch"])],
    "fork": [(r"0\.11\.", ["fork-redox.patch"]), (r"0\.12\.", ["fork-0.12-redox.patch"])],
    "sctk-adwaita": [(r"0\.11\.", ["sctk-adwaita-redox-no-helpers.patch"])],
    "compio-driver": [(r"0\.12\.", ["compio-driver-redox.patch"])],
}

for entry in extra.split():
    crate, pattern, path = entry.split(":", 2)
    CRATES.setdefault(crate, []).insert(0, (pattern, [path]))

def crate_patches(name, ver):
    for pattern, names in CRATES.get(name, []):
        if re.match(pattern, ver):
            return names
    return None

def apply(dst, label, names):
    for p in names:
        if p in skip:
            print(f"redox_cosmic: {label}: {p} skipped (REDOX_COSMIC_SKIP)", flush=True)
            continue
        print(f"redox_cosmic: {label} <- {p}", flush=True)
        subprocess.run(["patch", "-d", dst, "-p1", "--forward", "-i", os.path.join(patches, p)], check=True)

def canon(url):
    url = url.rstrip("/")
    return url[:-4] if url.endswith(".git") else url

# Packages per (repo, rev), and the URL spelling the lock uses for the repo
pkgs = {}
crates = {}
for block in open(lock).read().split("[[package]]")[1:]:
    name = re.search(r'^name = "([^"]+)"', block, re.M)
    reg = re.search(r'^source = "(registry|sparse)\+[^"]*crates\.io-index"', block, re.M)
    if name and reg and name.group(1) in CRATES:
        ver = re.search(r'^version = "([^"]+)"', block, re.M).group(1)
        if crate_patches(name.group(1), ver) is not None:
            crates.setdefault(name.group(1), set()).add(ver)
    src = re.search(r'^source = "git\+([^"?#]+)[^"#]*#([0-9a-f]+)"', block, re.M)
    if not (name and src):
        continue
    url, rev = src.group(1), src.group(2)
    repo = canon(url).split("github.com/")[-1]
    if repo in REPOS:
        pkgs.setdefault((repo, rev), (url, set()))[1].add(name.group(1))

if len({repo for repo, _ in pkgs}) != len(pkgs):
    sys.exit(f"redox_cosmic: more than one revision of a patched repo in {lock}: {sorted(pkgs)}")

def manifests(root):
    found = {}
    for d, dirs, files in os.walk(root):
        dirs[:] = [x for x in dirs if x not in (".git", "target")]
        if "Cargo.toml" in files:
            with open(os.path.join(d, "Cargo.toml"), "rb") as f:
                try:
                    name = tomllib.load(f).get("package", {}).get("name")
                except tomllib.TOMLDecodeError:
                    name = None
            if isinstance(name, str):
                found.setdefault(name, d)
    return found

tables = []
for (repo, rev), (url, names) in sorted(pkgs.items()):
    base = repo.split("/")[1]
    co = os.path.join(cargo_home, "git", "checkouts")
    cands = [os.path.join(co, d, rev[:7]) for d in os.listdir(co)
             if d.startswith(base + "-") and os.path.isdir(os.path.join(co, d, rev[:7]))]
    if not cands:
        sys.exit(f"redox_cosmic: no checkout of {repo}#{rev[:7]} in {co}")
    dst = os.path.join(out, base)
    shutil.copytree(cands[0], dst, symlinks=True)
    apply(dst, f"{base}@{rev[:7]}", REPOS[repo])
    where = manifests(dst)
    lines = [f"[patch.'{url}']"]
    for n in sorted(names):
        if n not in where:
            sys.exit(f"redox_cosmic: {n} not found in {repo}#{rev[:7]}")
        lines.append(f"{n} = {{ path = '{where[n]}' }}")
    tables.append("\n".join(lines))

crates_io = []
for name, ver in sorted((n, v) for n, vs in crates.items() for v in vs):
    cands = glob.glob(os.path.join(cargo_home, "registry", "cache", "*", f"{name}-{ver}.crate"))
    if not cands:
        sys.exit(f"redox_cosmic: {name}-{ver}.crate not in the cargo cache")
    dst = os.path.join(out, f"{name}-{ver}")
    with tarfile.open(cands[0]) as t:
        t.extractall(out, filter="data")
    apply(dst, f"{name}@{ver}", crate_patches(name, ver))
    # One [patch] key per version (cargo matches a patch to the locked
    # version by semver; the key only has to be unique)
    key = name if len(crates[name]) == 1 else f"{name}-{ver.replace('.', '_')}"
    pkg = "" if key == name else f", package = '{name}'"
    crates_io.append(f"{key} = {{ path = '{dst}'{pkg} }} # redox-cosmic")

s = open(manifest).read()
if crates_io:
    # A manifest may have a [patch.crates-io] of its own: TOML allows the table once
    m = re.search(r'^\[patch\.crates-io\][ \t]*\n', s, re.M)
    if m:
        s = s[:m.end()] + "\n".join(crates_io) + "\n" + s[m.end():]
    else:
        tables.append("[patch.crates-io]\n" + "\n".join(crates_io))
s += "\n# redox-cosmic: begin\n" + "\n\n".join(tables) + "\n"
open(manifest, "w").write(s)
PY

    # Lock the patched copies without moving any other locked version
    cargo metadata --manifest-path "${manifest}" --format-version 1 > /dev/null
}
