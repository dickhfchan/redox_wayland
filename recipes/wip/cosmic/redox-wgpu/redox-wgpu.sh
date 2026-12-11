# GPU (wgpu) rendering for libcosmic apps on Redox virgl. Source this from a
# recipe script, then call:
#
#     redox_wgpu <app Cargo.toml> [libcosmic short rev]
#
# after the recipe has put its Cargo.lock in place and before it locks
# (`cargo metadata`). It copies these crates from the cargo cache, patches
# them, and points the app's Cargo.toml at the copies:
#
# - wgpu-hal 22 (wgpu-hal-gles-fallback.patch): Mesa offers desktop OpenGL,
#   but virgl on a GLES-only host (ANGLE/Metal) can't do GL 3.3, and wgpu
#   then gives up instead of using OpenGL ES 3.
# - glyphon (glyphon-int-attribs.patch): no integer vertex attributes. They
#   draw nothing on virgl over ANGLE/Metal, so all text was invisible.
# - libcosmic at the given rev, for its iced (iced-wgpu.patch): device
#   limits an ES 3.0 GPU meets, a 16-byte uniform, and a log line when the
#   renderer falls back to tiny-skia. Also libcosmic-spawn-exit.patch: the
#   fork child of cosmic::process::spawn (dock and launcher app launches)
#   left with exit(), running the GPU process's exit handlers (Mesa's
#   teardown, on the parent's Wayland connection) in the copy; it crashed
#   every launch and sometimes got the dock disconnected. Now _exit().
# - cosmic-freedesktop-icons (freedesktop-icons-dir-cache.patch), when the
#   app uses it: icon lookups list each directory once instead of a stat per
#   theme directory and extension (seconds of startup on Redox).
# - trash 5.2.6 (trash-redox-mounts.patch), when the app uses it: Redox has
#   no mount table, so every trash operation failed ("Mount points cannot be
#   determined"); Files' Delete / Move to trash did nothing.
#
# Build the app with its `wgpu` feature; iced still falls back to tiny-skia
# when there is no GPU (ICED_BACKEND=tiny-skia forces it).

REDOX_WGPU_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

redox_wgpu() {
    local manifest="$1" rev="$2"
    local dir="${PWD}/redox-wgpu-crates"
    local cargo_home="${CARGO_HOME:-${HOME}/.cargo}"

    # Drop the path patches an earlier build added: the copies they point to
    # are made again below, after the fetch (an interrupted build can leave
    # them missing, and then cargo cannot even load the manifest). Section
    # headers left empty go too, so they can be added again without
    # duplicating a table.
    awk -v d="path = '${dir}/" '
        index($0, d) { next }
        { lines[n++] = $0 }
        END {
            for (i = 0; i < n; i++) {
                if (lines[i] ~ /^\[patch/ && (i + 1 == n || lines[i + 1] ~ /^[[:space:]]*$/ || lines[i + 1] ~ /^\[/))
                    continue
                print lines[i]
            }
        }' "${manifest}" > "${manifest}.tmp" && mv "${manifest}.tmp" "${manifest}"

    cargo fetch --manifest-path "${manifest}"
    rm -rf "${dir}"
    mkdir -p "${dir}"

    cp -r "$(ls -d "${cargo_home}"/registry/src/*/wgpu-hal-22.0.0 | head -n 1)" "${dir}/wgpu-hal"
    patch -d "${dir}/wgpu-hal" -p1 < "${REDOX_WGPU_DIR}/wgpu-hal-gles-fallback.patch"
    cp -r "$(ls -d "${cargo_home}"/git/checkouts/glyphon-*/6ef9d12 | head -n 1)" "${dir}/glyphon"
    patch -d "${dir}/glyphon" -p1 < "${REDOX_WGPU_DIR}/glyphon-int-attribs.patch"

    # Icon lookups: the pop-os/freedesktop-icons revision the apps lock
    local icons
    icons="$(ls -d "${cargo_home}"/git/checkouts/freedesktop-icons-*/7a61a70 2>/dev/null | head -n 1)"
    if [ -n "${icons}" ] && grep -q 'pop-os/freedesktop-icons#7a61a70' "$(dirname "${manifest}")/Cargo.lock" 2>/dev/null; then
        cp -r "${icons}" "${dir}/freedesktop-icons"
        patch -d "${dir}/freedesktop-icons" -p1 < "${REDOX_WGPU_DIR}/freedesktop-icons-dir-cache.patch"
        if ! grep -q "^cosmic-freedesktop-icons = { path = '${dir}/freedesktop-icons' }" "${manifest}"; then
            printf "\n[patch.'https://github.com/pop-os/freedesktop-icons']\ncosmic-freedesktop-icons = { path = '%s/freedesktop-icons' }\n" "${dir}" >> "${manifest}"
        fi
    fi

    # Trash: the crates.io release the apps lock
    if grep -A1 '^name = "trash"$' "$(dirname "${manifest}")/Cargo.lock" 2>/dev/null | grep -q '^version = "5.2.6"$'; then
        cp -r "$(ls -d "${cargo_home}"/registry/src/*/trash-5.2.6 | head -n 1)" "${dir}/trash"
        patch -d "${dir}/trash" -p1 < "${REDOX_WGPU_DIR}/trash-redox-mounts.patch"
        if ! grep -q "^trash = { path = '${dir}/trash' }" "${manifest}"; then
            if grep -q '^\[patch\.crates-io\]' "${manifest}"; then
                sed -i "/^\[patch\.crates-io\]/a trash = { path = '${dir}/trash' }" "${manifest}"
            else
                printf "\n[patch.crates-io]\ntrash = { path = '%s/trash' }\n" "${dir}" >> "${manifest}"
            fi
        fi
    fi

    if [ -n "${rev}" ]; then
        cp -r "$(ls -d "${cargo_home}"/git/checkouts/libcosmic-*/"${rev}" | head -n 1)" "${dir}/libcosmic"
        patch -d "${dir}/libcosmic" -p1 < "${REDOX_WGPU_DIR}/iced-wgpu.patch"
        # cosmic::process::spawn: the forked child leaves with _exit, not exit
        patch -d "${dir}/libcosmic" -p1 < "${REDOX_WGPU_DIR}/libcosmic-spawn-exit.patch"
        # Every jackpot51/libcosmic git reference (rev or branch, as a
        # dependency or a [patch] entry) becomes the patched copy; other keys
        # such as features stay. The caller's lock must point at ${rev}.
        local git_spec='git = "https://github.com/jackpot51/libcosmic", (rev|branch) = "[^"]*"'
        sed -i -E \
            -e "/^libcosmic = \{/s#${git_spec}#path = '${dir}/libcosmic'#" \
            -e "/^cosmic-config = \{/s#${git_spec}#path = '${dir}/libcosmic/cosmic-config'#" \
            "${manifest}"
        grep -q "^libcosmic = { path = '${dir}/libcosmic'" "${manifest}" || {
            echo "redox_wgpu: no jackpot51/libcosmic git reference in ${manifest}" >&2
            return 1
        }
    fi

    # cosmic-config must come from the same patched libcosmic: an upstream
    # copy (pulled in by e.g. cosmic-settings-config) won't match its iced
    if [ -n "${rev}" ] && ! grep -q "^cosmic-config = { path = '${dir}/libcosmic/cosmic-config'" "${manifest}"; then
        if grep -q "^\[patch\.'https://github\.com/pop-os/libcosmic'\]" "${manifest}"; then
            sed -i "/^\[patch\.'https:\/\/github\.com\/pop-os\/libcosmic'\]/a cosmic-config = { path = '${dir}/libcosmic/cosmic-config' }" "${manifest}"
        else
            printf "\n[patch.'https://github.com/pop-os/libcosmic']\ncosmic-config = { path = '%s/libcosmic/cosmic-config' }\n" "${dir}" >> "${manifest}"
        fi
    fi

    # The entries are added once, so the manifest may be patched in place
    if ! grep -q "^wgpu-hal = { path = '${dir}/wgpu-hal' }" "${manifest}"; then
        if grep -q '^\[patch\.crates-io\]' "${manifest}"; then
            sed -i "/^\[patch\.crates-io\]/a wgpu-hal = { path = '${dir}/wgpu-hal' }" "${manifest}"
        else
            printf "\n[patch.crates-io]\nwgpu-hal = { path = '%s/wgpu-hal' }\n" "${dir}" >> "${manifest}"
        fi
    fi
    if ! grep -q "^iced_glyphon = { path = '${dir}/glyphon' }" "${manifest}"; then
        printf "\n[patch.'https://github.com/pop-os/glyphon.git']\niced_glyphon = { path = '%s/glyphon' }\n" "${dir}" >> "${manifest}"
    fi
}
